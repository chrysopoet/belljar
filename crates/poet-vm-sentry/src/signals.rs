//! Signal delivery, SIMD state save/restore, `rt_sigreturn`, `execve` register entry, and
//! interruptible wait/sleep/timer helpers.

use core::arch::asm;
use core::sync::atomic::Ordering;

use poet_vm_linux::counts;
use poet_vm_linux::{Delivery, ExecStart, Memory, Regs, Sentry, Step, errno, nr};

use crate::STATE;
use crate::guest_mem::GuestMemory;
use crate::layout::outside_word;
use crate::mmu::note_space;
use crate::sync::{
    ALARM_TICKS, DETERMINISTIC, SIGNAL_SLOTS, clock_ticks, count_threads, fault, frequency,
    host_thread_call, host_wait, lock, now_ticks, ns_of, pass_time, ticks,
};

/// Wakes what the call changed: a pipe's or a process's waiters, and a
/// thread that waits and was sent a signal.
pub(crate) fn wake_waiters(sentry: &mut Sentry<'static, GuestMemory>) {
    while let Some(w) = sentry.wake_due() {
        host_thread_call(1, [w.addr, u64::from(w.count), u64::from(w.bitset), 0]);
    }
    if sentry.signals_active() {
        while let Some(waiting) = sentry.interrupt_due() {
            host_thread_call(5, [u64::from(waiting), 0, 0, 0]);
        }
    }
}

/// The host runs the new thread in `new`. When its process ended while it started, the host
/// stops it now; whoever ended the process frees its slot.
#[inline(never)]
pub(crate) fn thread_started(new: u32) {
    let stop = {
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        match unsafe { (*STATE.0.get()).sentry() } {
            // Keep the reservation until the host has finished stopping
            // this occupant. A concurrent free_slots otherwise permits reuse.
            Some(sentry) if sentry.thread_ending(new) => 1 << new,
            Some(sentry) => sentry.thread_started(new),
            None => 0,
        }
    };
    if stop != 0 {
        host_thread_call(4, [stop, 0, 0, 0]);
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        if let Some(sentry) = unsafe { (*STATE.0.get()).sentry() } {
            sentry.thread_started(new);
        }
    }
}

/// The threads in `mask`, which the host has stopped, have their slots freed. A thread the host
/// is still starting is waited for, and stopped by whoever started it.
#[inline(never)]
pub(crate) fn free_slots(slot: u32, mask: u64) {
    let mut left = mask;
    while left != 0 {
        {
            let _guard = lock();
            // SAFETY: under the lock (see `Cell`).
            let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
                return;
            };
            // Other threads ran while the lock was let go: this call's space and process are the
            // ones to end the others in.
            note_space();
            sentry.on_thread(slot);
            left = sentry.free_slots(left);
            wake_waiters(sentry);
            count_threads(sentry);
        }
        if left != 0 {
            host_thread_call(2, [50_000, 0, 0, 0]);
        }
    }
}

/// Whether a signal is due for the thread in `slot`.
#[inline(never)]
pub(crate) fn signal_due(slot: u32) -> bool {
    // No signal was sent to the thread, none from outside the world, and its mask did not change:
    // nothing is due.
    if SIGNAL_SLOTS.load(Ordering::Acquire) & (1 << slot) == 0
        && outside_word().load(Ordering::Acquire) == 0
    {
        return false;
    }
    let _guard = lock();
    counts::add(counts::SIGNAL_CHECKS, 1);
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        return false;
    };
    sentry.on_thread(slot);
    // A signal from outside goes to the foreground group, and cuts short its other waits.
    sentry.take_outside();
    wake_waiters(sentry);
    sentry.signal_due()
}

/// A sleep of `ns` nanoseconds on the host, which goes on for what is left when a signal's wake
/// found none due. Gives the host's answer.
#[inline(never)]
pub(crate) fn sleep(slot: u32, ns: u64) -> u64 {
    let (start, frequency) = (ticks(), frequency().max(1));
    let mut left = ns;
    loop {
        let (asked, cut) = match alarm_capped(Some(left)) {
            (Some(asked), cut) => (asked, cut),
            (None, _) => (left, false),
        };
        let answer = host_thread_call(2, [asked, 0, 0, 0]);
        if answer == 0 {
            pass_time(asked);
            // The world's next timer, not the sleep, ended it: the sleep goes on unless its signal
            // is due.
            if !cut {
                return 0;
            }
            if alarm_rang(slot) {
                return (-errno::EINTR) as u64;
            }
        } else if answer as i64 != -errno::EINTR || signal_due(slot) {
            return answer;
        }
        // A deterministic world's sleep spent only what it asked for; one cut short by a signal
        // spent none.
        if DETERMINISTIC.load(Ordering::Relaxed) {
            if answer == 0 {
                left -= asked;
            }
        } else {
            let spent = (u128::from(ticks().wrapping_sub(start)) * 1_000_000_000
                / u128::from(frequency)) as u64;
            left = ns.saturating_sub(spent);
        }
        if left == 0 {
            return 0;
        }
    }
}

/// A futex wait of the program on the host. A wait a signal ended with none due is a wake the
/// program may see; one the world's next timer ended goes on, for what is left of its own limit,
/// unless the timer's signal is due.
#[inline(never)]
pub(crate) fn futex_wait(slot: u32, w: poet_vm_linux::Wait) -> u64 {
    let start = now_ticks();
    loop {
        let left = w
            .timeout_ns
            .map(|limit| limit.saturating_sub(ns_of(now_ticks().wrapping_sub(start))));
        let (limit, cut) = alarm_capped(left);
        match host_wait(w.addr, w.value, w.bitset, limit) {
            r if cut && r as i64 == -errno::ETIMEDOUT => {
                if alarm_rang(slot) {
                    return (-errno::EINTR) as u64;
                }
            }
            r if r as i64 == -errno::EINTR && !signal_due(slot) => return 0,
            r => return r,
        }
    }
}

/// A wait's time limit, cut to the world's next timer: the limit, and whether the timer cut it.
/// One load when no process has a timer.
#[inline]
pub(crate) fn alarm_capped(limit: Option<u64>) -> (Option<u64>, bool) {
    let at = ALARM_TICKS.load(Ordering::Acquire);
    if at == u64::MAX {
        return (limit, false);
    }
    let left = ns_of(at.saturating_sub(now_ticks()));
    match limit {
        Some(own) if own <= left => (Some(own), false),
        _ => (Some(left), true),
    }
}

/// The world's next timer ended a wait: fires what is due, cuts short the waits its signals reach,
/// and gives whether a signal is now due for the thread in `slot`.
#[inline(never)]
fn alarm_rang(slot: u32) -> bool {
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        return false;
    };
    // The thread is in the sentry, not waiting, so its own signal does not cut its next wait
    // short; it waits again, as a thread a signal reaches, when none is due.
    sentry.on_thread(slot);
    sentry.at(clock_ticks());
    sentry.fire_alarms();
    wake_waiters(sentry);
    let due = sentry.signal_due();
    if !due {
        sentry.waits_again();
    }
    due
}

/// The registers of the program, from the frame the vectors saved and the system registers.
#[inline(never)]
fn read_regs(f: &[u64]) -> Regs {
    let (sp, pc, pstate): (u64, u64, u64);
    // SAFETY: reading the program's SP_EL0, ELR_EL1 and SPSR_EL1 has no effect.
    unsafe {
        asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack));
        asm!("mrs {}, elr_el1", out(reg) pc, options(nomem, nostack));
        asm!("mrs {}, spsr_el1", out(reg) pstate, options(nomem, nostack));
    }
    let mut x = [0u64; 31];
    x.copy_from_slice(&f[..31]);
    Regs { x, sp, pc, pstate }
}

/// Puts `regs` where the vectors' `eret` takes them from: the frame and the system registers.
#[inline(never)]
fn write_regs(f: &mut [u64], regs: &Regs) {
    f[..31].copy_from_slice(&regs.x);
    // SAFETY: the registers of the program this vCPU runs, which the `eret` that follows reads;
    // nothing in the sentry uses them.
    unsafe {
        asm!("msr sp_el0, {}", in(reg) regs.sp, options(nomem, nostack));
        asm!("msr elr_el1, {}", in(reg) regs.pc, options(nomem, nostack));
        asm!("msr spsr_el1, {}", in(reg) regs.pstate, options(nomem, nostack));
    }
}

/// Delivers the signal due after a call that answered `f[0]`: a handler's frame is
/// written and the registers become its entry, and `None` is given; a signal whose action ends
/// the process gives the step that does it.
#[inline(never)]
pub(crate) fn deliver_signal(
    sentry: &mut Sentry<'static, GuestMemory>,
    f: &mut [u64],
    call: u64,
    first: u64,
) -> Option<Step> {
    let mut regs = read_regs(f);
    match sentry.deliver(&mut regs, call, first) {
        Delivery::None => None,
        Delivery::Handled => {
            save_vectors(sentry, regs.sp);
            write_regs(f, &regs);
            None
        }
        Delivery::Fatal(step) => Some(step),
    }
}

/// Delivers a synchronous `SIGSEGV` for an unhandled memory abort when the process installed a
/// handler; returns `2` so the vectors restore the full register frame into the handler, or `1`
/// to terminate the world with `GuestFault`.
#[inline(never)]
pub(crate) fn deliver_fault(
    sentry: &mut Sentry<'static, GuestMemory>,
    f: &mut [u64],
    far: u64,
    accerr: bool,
) -> u64 {
    let mut regs = read_regs(f);
    if sentry.deliver_sigsegv(&mut regs, far, accerr) {
        save_vectors(sentry, regs.sp);
        write_regs(f, &regs);
        2
    } else {
        1
    }
}

// The sentry uses the soft-float ABI. Only these instructions touch the interrupted SIMD state.
fn save_vectors(sentry: &mut Sentry<'static, GuestMemory>, frame: u64) {
    use poet_vm_linux::signal::{FPSIMD_OFFSET, FPSIMD_SIZE};
    let Some(area) = sentry
        .memory_mut()
        .bytes_mut(frame + FPSIMD_OFFSET as u64, FPSIMD_SIZE)
    else {
        fault();
    };
    // SAFETY: the aligned handler frame was just written, and the stores fit its vector record.
    unsafe {
        asm!(
            ".arch_extension simd",
            "mrs x1, fpsr",
            "mrs x2, fpcr",
            "stp w1, w2, [x0, #8]",
            "stp q0, q1, [x0, #16]",
            "stp q2, q3, [x0, #48]",
            "stp q4, q5, [x0, #80]",
            "stp q6, q7, [x0, #112]",
            "stp q8, q9, [x0, #144]",
            "stp q10, q11, [x0, #176]",
            "stp q12, q13, [x0, #208]",
            "stp q14, q15, [x0, #240]",
            "stp q16, q17, [x0, #272]",
            "stp q18, q19, [x0, #304]",
            "stp q20, q21, [x0, #336]",
            "stp q22, q23, [x0, #368]",
            "stp q24, q25, [x0, #400]",
            "stp q26, q27, [x0, #432]",
            "stp q28, q29, [x0, #464]",
            "stp q30, q31, [x0, #496]",
            in("x0") area.as_mut_ptr(), out("x1") _, out("x2") _, options(nostack)
        );
    }
}

fn restore_vectors(sentry: &Sentry<'static, GuestMemory>, frame: u64) {
    use poet_vm_linux::signal::{FPSIMD_OFFSET, FPSIMD_SIZE};
    let Some(area) = sentry
        .memory()
        .bytes(frame + FPSIMD_OFFSET as u64, FPSIMD_SIZE)
    else {
        fault();
    };
    // SAFETY: sigreturn validated the whole frame. The sentry uses no vector registers.
    unsafe {
        asm!(
            ".arch_extension simd",
            "ldp w1, w2, [x0, #8]",
            "msr fpsr, x1",
            "msr fpcr, x2",
            "ldp q0, q1, [x0, #16]",
            "ldp q2, q3, [x0, #48]",
            "ldp q4, q5, [x0, #80]",
            "ldp q6, q7, [x0, #112]",
            "ldp q8, q9, [x0, #144]",
            "ldp q10, q11, [x0, #176]",
            "ldp q12, q13, [x0, #208]",
            "ldp q14, q15, [x0, #240]",
            "ldp q16, q17, [x0, #272]",
            "ldp q18, q19, [x0, #304]",
            "ldp q20, q21, [x0, #336]",
            "ldp q22, q23, [x0, #368]",
            "ldp q24, q25, [x0, #400]",
            "ldp q26, q27, [x0, #432]",
            "ldp q28, q29, [x0, #464]",
            "ldp q30, q31, [x0, #496]",
            in("x0") area.as_ptr(), out("x1") _, out("x2") _, options(nostack)
        );
    }
}

/// `rt_sigreturn`: every register comes back from the frame at the stack pointer, and the vectors
/// restore them all (answer 2). A stack with no frame ends the world, as Linux ends the process.
#[inline(never)]
pub(crate) fn sigreturn(f: &mut [u64], slot: u32) -> u64 {
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        fault();
    };
    note_space();
    sentry.on_thread(slot);
    let mut regs = read_regs(f);
    let frame = regs.sp;
    if !sentry.sigreturn(&mut regs) {
        fault();
    }
    restore_vectors(sentry, frame);
    write_regs(f, &regs);
    2
}

/// Starts the program `execve` loaded: its 16 random bytes from the host, then
/// Linux's registers. Every general register is zero in the frame, and the caller's answer 2 has
/// the vectors restore all 31 of them; the SIMD registers, `FPCR`, `FPSR` and `TPIDR_EL0` are
/// zeroed here, and the program resumes at its entry with its stack.
pub(crate) fn exec_start(f: &mut [u64], start: ExecStart) {
    let answer: u64;
    // SAFETY: the forwarded `getrandom`, which the host answers by writing the program's memory
    // at `random_at`, the stack the sentry just wrote and backed.
    unsafe {
        asm!(
            "hvc #0",
            inout("x0") start.random_at => answer,
            in("x1") 16u64,
            in("x2") 0u64,
            in("x8") nr::GETRANDOM,
            options(nostack),
        );
    }
    if answer != 16 {
        fault();
    }
    f[..31].fill(0);
    // SAFETY: the registers of the program this vCPU runs, which the `eret` that follows the
    // call's return reads; nothing in the sentry uses them. EL0t, with interrupts masked, as the
    // host starts a program. The SIMD registers are cleared through their encodings (`movi vN.2d,
    // #0`), as the sentry is built without SIMD; CPACR_EL1 lets EL1 run them.
    unsafe {
        asm!(
            "msr elr_el1, {entry}",
            "msr sp_el0, {sp}",
            "msr tpidr_el0, xzr",
            "msr spsr_el1, {spsr}",
            "msr s3_3_c4_c4_0, xzr", // FPCR
            "msr s3_3_c4_c4_1, xzr", // FPSR
            ".inst 0x6f00e400", ".inst 0x6f00e401", ".inst 0x6f00e402", ".inst 0x6f00e403",
            ".inst 0x6f00e404", ".inst 0x6f00e405", ".inst 0x6f00e406", ".inst 0x6f00e407",
            ".inst 0x6f00e408", ".inst 0x6f00e409", ".inst 0x6f00e40a", ".inst 0x6f00e40b",
            ".inst 0x6f00e40c", ".inst 0x6f00e40d", ".inst 0x6f00e40e", ".inst 0x6f00e40f",
            ".inst 0x6f00e410", ".inst 0x6f00e411", ".inst 0x6f00e412", ".inst 0x6f00e413",
            ".inst 0x6f00e414", ".inst 0x6f00e415", ".inst 0x6f00e416", ".inst 0x6f00e417",
            ".inst 0x6f00e418", ".inst 0x6f00e419", ".inst 0x6f00e41a", ".inst 0x6f00e41b",
            ".inst 0x6f00e41c", ".inst 0x6f00e41d", ".inst 0x6f00e41e", ".inst 0x6f00e41f",
            entry = in(reg) start.entry,
            sp = in(reg) start.sp,
            spsr = in(reg) 0x340u64,
            options(nostack),
        );
    }
}
