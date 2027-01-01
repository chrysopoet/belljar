//! poet-vm's sentry: the guest's kernel privilege. The vectors (`vectors.S`) call in here for each
//! system call the program makes, and `poet-vm-linux` answers the file calls from the image.
//!
//! The host writes the control block before the run and reads the result block after it. Each of
//! the program's threads runs on a vCPU of its own, so the sentry's state is a single
//! static behind a lock that every call and every fault takes. A call that waits (a futex, a
//! sleep) or starts a thread lets go of the lock first, and the host carries it out.
//!
//! The program's memory is backed on first touch: the sentry hands a block of the pool
//! to each 2 MiB block of the program's address space the first time the program or the sentry
//! touches it, and takes it back when nothing maps it. The addresses in `layout.rs` are those of
//! the host's `poet-vm-hvf/src/layout.rs`: a change there is a change here.

#![no_std]
#![no_main]

mod guest_mem;
mod l3;
mod layout;
mod mmu;
mod signals;
mod sync;

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::sync::atomic::Ordering;

use poet_vm_image::{Image, MAX_SHARED, ReadSet};
use poet_vm_linux::counts;
use poet_vm_linux::heap::prot;
#[cfg(feature = "counts")]
use poet_vm_linux::pool::Origin;
use poet_vm_linux::{
    Clock, Heap, LayerZone, Memory, Processes, Sentry, Step, ThreadExit, errno, nr,
};
use poet_vm_ring as ring;

use crate::guest_mem::GuestMemory;
use crate::l3::{ensure_l3, forget_pages, guard_first_block};
use crate::layout::{
    ADDRESS, AF, AP_EL0, AP_RO, BITS, BITS_WORDS, BLOCK, BLOCK_DESC, CLONE_FRAMES, CONTROL,
    CONTROL_BASE, CONTROL_CAPS, CONTROL_CPUS, CONTROL_DETERMINISTIC, CONTROL_DIR, CONTROL_EPOCH,
    CONTROL_MEMORY_OUT, CONTROL_SHARED, CONTROL_STREAMS, COW, FILE, FRAME_WORDS, GUARD, IMAGE_BASE,
    IMAGE_MAX, LAYER_BASE, LAYER_MAX, MAGIC_CONTROL, MAGIC_RESULT, MAX_INITIAL_SEGMENTS, MISSES,
    PAGE, PAGE_DESC, PROCESSES_VA, PROGRAM, PROGRAM_ATTRS, PROGRAM_LOW, PROT_HINT, PROT_RO, PXN,
    RESULT, SEGMENTS_TABLE, SH_INNER, SHARED_TABLE, SIGRETURN_L3, SIGRETURN_PAGE, SIGRETURN_VA,
    STACK_ATTRS, STACK_END, STACK_START, TABLE_DESC, TABLES, TABLES_END, UXN, WINDOW, block_attrs,
    compact_build, first_space, outside_word, page_attrs, prot_extra, read_only_list, read_u64,
    stack_base, write_u64,
};
use crate::mmu::{
    Backing, RO_LIVE, Seen, TABLES_USED, Writing, back, back_as, back_fault_with, copy_block,
    entry, name_block, name_copy, note_space, read_entry, writable_fault, write_entry, zero_block,
};
use crate::signals::{
    alarm_capped, deliver_fault, deliver_signal, exec_start, free_slots, futex_wait, signal_due,
    sigreturn, sleep, thread_started, wake_waiters,
};
#[cfg(feature = "counts")]
use crate::sync::DISPATCH;
use crate::sync::{
    ALARM_TICKS, DETERMINISTIC, PINS, RUN_TICKS, SIGNAL_SLOTS, TICKS_PER_US, clock_ticks,
    count_threads, fault, fault_or_out_of_memory, free_block, frequency, give_back, host_link_call,
    host_thread_call, host_wait, lock, pass_time, pool, ring_write, slot, spill, start_thread,
    sync_code_range, ticks,
};

global_asm!(include_str!("vectors.S"));
// The sentry's own memcpy, 64 bytes a step.
global_asm!(include_str!("memcpy.S"));

pub(crate) struct State {
    /// Made once, at the start; `ready` says it is. Not an `Option`, so the state is zeroes and
    /// lies in `.bss`, not in the binary the host copies into each world.
    sentry: MaybeUninit<Sentry<'static, GuestMemory>>,
    /// The image's shared images, opened by `start` to open the image with them (ADR kpw8); kept
    /// here, not on the start's stack, which holds the sentry while it is made.
    shared: [MaybeUninit<Image<'static>>; MAX_SHARED],
    ready: bool,
    start: u64,
    frequency: u64,
    /// Whether the host turned the ring on for this world.
    ring_on: bool,
    /// The sequence number of the last request this sentry made on the ring.
    ring_seq: u64,
}

impl State {
    pub(crate) fn sentry(&mut self) -> Option<&mut Sentry<'static, GuestMemory>> {
        // SAFETY: `ready` is set only after the sentry is written.
        self.ready.then(|| unsafe { self.sentry.assume_init_mut() })
    }
}

/// The sentry's state, touched only under `LOCK` (and by `start`, before any other thread).
pub(crate) struct Cell(pub(crate) UnsafeCell<State>);
// SAFETY: see the type's doc comment; no interrupts are taken.
unsafe impl Sync for Cell {}

pub(crate) static STATE: Cell = Cell(UnsafeCell::new(State {
    sentry: MaybeUninit::uninit(),
    shared: [const { MaybeUninit::uninit() }; MAX_SHARED],
    ready: false,
    start: 0,
    frequency: 0,
    ring_on: false,
    ring_seq: 0,
}));

/// Called by the vectors once, before the program runs: checks the control block, opens the
/// image (the host verified it before mapping it), and records the start tick.
#[unsafe(no_mangle)]
extern "C" fn sentry_start() {
    if read_u64(CONTROL) != MAGIC_CONTROL {
        fault();
    }
    let base = read_u64(CONTROL + 8);
    let len = read_u64(CONTROL + 16);
    if base != IMAGE_BASE || len == 0 || len > IMAGE_MAX {
        fault();
    }
    // SAFETY: the host maps `len` bytes of the image at IMAGE_BASE, read-only, for the whole run.
    let bytes = unsafe { core::slice::from_raw_parts(IMAGE_BASE as *const u8, len as usize) };
    // The image, and after it its base and its shared images when it has them, in the same range
    // (ADR kpw8).
    let (own, base_at, base_len) = (
        read_u64(CONTROL_BASE),
        read_u64(CONTROL_BASE + 8),
        read_u64(CONTROL_BASE + 16),
    );
    let part = |at: u64, len: u64| match bytes.get(at as usize..at.saturating_add(len) as usize) {
        Some(b) => Image::open_tables(b),
        None => fault(),
    };
    let count = read_u64(CONTROL_SHARED);
    if count > MAX_SHARED as u64 {
        fault();
    }
    // SAFETY: `start` runs before any other thread, and alone touches `shared`.
    let shared = unsafe { &mut (*STATE.0.get()).shared };
    let mut opened = Ok(());
    for (k, slot) in shared.iter_mut().enumerate().take(count as usize) {
        let row = SHARED_TABLE + 16 * k as u64;
        match part(read_u64(row), read_u64(row + 8)) {
            Ok(image) => {
                slot.write(image);
            }
            Err(e) => {
                opened = Err(e);
                break;
            }
        }
    }
    let opened = opened.and_then(|()| {
        // SAFETY: the first `count` slots were written above, or `opened` is an error.
        let shared = unsafe {
            core::slice::from_raw_parts(shared.as_ptr().cast::<Image<'static>>(), count as usize)
        };
        let base = match base_len {
            0 => None,
            _ => Some(part(base_at, base_len)?),
        };
        match bytes.get(..own as usize) {
            Some(own) => Image::open_with(own, base.as_ref(), shared),
            None => fault(),
        }
    });
    let Ok(image) = opened else {
        fault();
    };
    if image.number_space() as usize > BITS_WORDS * 64 {
        fault();
    }
    let reads = ReadSet::distinct(&BITS, &MISSES);
    // The break's base, the pool and the warm reserve, from the host. The
    // hold time is 250 ms.
    let (heap_base, pool_blocks, reserve) = (
        read_u64(CONTROL + 24),
        read_u64(CONTROL + 32),
        read_u64(CONTROL + 40),
    );
    let (loaded, tables) = (read_u64(CONTROL + 104), read_u64(CONTROL + 112));
    let (hold, reserve) = if compact_build() {
        (0, 0)
    } else {
        (frequency() / 4, reserve)
    };
    if tables == 0 || TABLES + tables * 0x1000 > TABLES_END {
        fault();
    }
    // This frame holds the sentry while it is made, the deepest the stack goes: it must stay in
    // the stack's 64 KiB, above the tables. The table of processes is a block of the
    // sentry's area for that, not a part of the sentry.
    let sp: u64;
    // SAFETY: reading the stack pointer has no effect.
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack)) };
    if sp < TABLES_END {
        fault();
    }
    TABLES_USED.store(tables, Ordering::Relaxed);
    if pool()
        .reset(pool_blocks as usize, loaded as usize, reserve, hold)
        .is_none()
    {
        // The host loaded more blocks than the world may use.
        if loaded > pool_blocks {
            write_u64(CONTROL_MEMORY_OUT, 1);
        }
        fault();
    }
    // The table of processes, in a block of its own.
    if back_as(PROCESSES_VA, STACK_ATTRS).is_none() {
        fault_or_out_of_memory();
    }
    // Map the read-only, EL0-executable rt_sigreturn trampoline page in the shared SENTRY_AREA
    // level 1 entry so signal handlers return without executing from an NX stack.
    let Some(sig_e) = entry(SIGRETURN_VA, true) else {
        fault();
    };
    let sig_pa = core::ptr::addr_of!(SIGRETURN_PAGE) as u64;
    let sig_l3 = SIGRETURN_L3.0.get() as u64;
    let sig_attrs = PAGE_DESC | AF | SH_INNER | AP_EL0 | AP_RO | PROT_RO | PXN;
    write_entry(sig_l3, (sig_pa & ADDRESS) | sig_attrs);
    // SAFETY: publish the level 3 page entry before wiring the level 2 table descriptor.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    write_entry(sig_e as u64, (sig_l3 & ADDRESS) | TABLE_DESC);
    // SAFETY: publish the level 2 table descriptor before entering EL0.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    // A program the host loaded in the first block: the block becomes a slot with its guard pages.
    if let Some(e) = entry(0, false) {
        if read_entry(e as u64) & 0b11 == BLOCK_DESC && guard_first_block(e as u64).is_none() {
            fault();
        }
    }
    // The program's segments lie below the break, from the program memory's start.
    // A program the host loaded below the sentry's block has its break there too.
    let (floor, limit, other) = if heap_base < PROGRAM.0 {
        (PROGRAM_LOW.0, PROGRAM_LOW.1, PROGRAM)
    } else {
        (PROGRAM.0, PROGRAM.1, PROGRAM_LOW)
    };
    let Some(heap) = Heap::split(heap_base, limit, WINDOW.0, WINDOW.1)
        .and_then(|h| h.with_floor(floor))
        .and_then(|h| h.with_other_range(other))
        .and_then(|h| h.with_stack(STACK_START, STACK_END))
    else {
        fault();
    };
    let cpus = read_u64(CONTROL_CPUS).min(64) as u32;
    let caps = poet_vm_linux::caps::Caps {
        hwcap: read_u64(CONTROL_CAPS),
        hwcap2: read_u64(CONTROL_CAPS + 8),
    };
    // The layer, when the world writes one: the host made it empty with `poet-vm-image`, in
    // memory the program cannot reach, with the descriptors' paths after it.
    let layer_base = read_u64(CONTROL + 64);
    let mut layer = None;
    if layer_base != 0 {
        let (layer_len, budget, paths) = (
            read_u64(CONTROL + 72),
            read_u64(CONTROL + 80),
            read_u64(CONTROL + 88),
        );
        if layer_base != LAYER_BASE
            || layer_len == 0
            || paths < layer_base + layer_len
            || paths + LayerZone::PATHS_LEN as u64 > LAYER_BASE + LAYER_MAX
            || budget == 0
            || budget > u32::MAX as u64
        {
            fault();
        }
        // SAFETY: the host maps the layer and the paths at these addresses, for EL1 only, for the
        // whole run; nothing else in the guest refers to them.
        let (mem, pool) = unsafe {
            (
                core::slice::from_raw_parts_mut(layer_base as *mut u8, layer_len as usize),
                core::slice::from_raw_parts_mut(paths as *mut u8, LayerZone::PATHS_LEN),
            )
        };
        layer = Some(LayerZone {
            mem,
            budget: budget as u32,
            paths: pool,
        });
    }
    // The wall clock, from the host's time at the start of the run; in a deterministic world a
    // fixed date, and the run's own counter from 0.
    let deterministic = read_u64(CONTROL_DETERMINISTIC) == 1;
    DETERMINISTIC.store(deterministic, Ordering::Relaxed);
    RUN_TICKS.store(0, Ordering::Relaxed);
    TICKS_PER_US.store((frequency() / 1_000_000).max(1), Ordering::Relaxed);
    let clock = Clock {
        epoch_ns: read_u64(CONTROL_EPOCH) as i64,
        start: if deterministic { 0 } else { ticks() },
        frequency: frequency(),
    };
    let state = STATE.0.get();
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`); the table of processes is handed over once, here,
    // before any other thread runs. Its block is backed above, for EL1 alone, by the level 1 entry
    // every space shares, and nothing else lies in it. It is zeroes when first backed, which is
    // `Processes::NEW`, and the sentry alone touches it from here on.
    unsafe {
        let mem = GuestMemory {
            child_copy: None,
            image_len: len,
            stage: 0,
            spaces: first_space(),
            records: false,
            watches: false,
        };
        let table = &mut *(PROCESSES_VA as *mut Processes);
        // Written into its place, and the layer given there, so the start's stack holds one
        // sentry while it is made.
        let sentry = (*state).sentry.write(
            Sentry::new(image, mem, reads, table)
                .with_heap(heap)
                .with_cpus(cpus)
                .with_caps(caps)
                .with_clock(clock)
                .with_signal_word(&SIGNAL_SLOTS)
                .with_alarm_word(&ALARM_TICKS)
                .with_outside_word(outside_word())
                .with_read_only(read_only_list()),
        );
        if let Some(zone) = layer {
            sentry.attach_layer(zone);
        }
        (*state).ready = true;
        (*state).frequency = frequency();
        (*state).start = ticks();
        (*state).ring_on = read_u64(ring::CONTROL_RING_ON) != 0;
        // The first program's standard streams and working folder, as the caller gave them.
        if let Some(sentry) = (*state).sentry() {
            // Enforce NX on the initially backed stack and loaded program blocks, then apply
            // exact ELF segment protections written by the host into SEGMENTS_TABLE.
            if sentry
                .memory_mut()
                .protect(
                    STACK_START,
                    STACK_END - STACK_START,
                    prot::READ | prot::WRITE,
                )
                .is_none()
            {
                fault();
            }
            if heap_base > floor
                && sentry
                    .memory_mut()
                    .protect(floor, heap_base - floor, prot::READ | prot::WRITE)
                    .is_none()
            {
                fault();
            }
            let seg_count = read_u64(SEGMENTS_TABLE);
            if seg_count > MAX_INITIAL_SEGMENTS as u64 {
                fault();
            }
            for i in 0..seg_count {
                let row = SEGMENTS_TABLE + 8 + i * 24;
                let vaddr = read_u64(row);
                let memsz = read_u64(row + 8);
                let seg_prot = read_u64(row + 16);
                if memsz == 0 {
                    continue;
                }
                let seg_start = vaddr / PAGE * PAGE;
                let Some(seg_end) = vaddr.checked_add(memsz).map(|e| e.div_ceil(PAGE) * PAGE)
                else {
                    fault();
                };
                sentry.register_segment(seg_start, seg_end, seg_prot);
                if sentry
                    .memory_mut()
                    .protect(seg_start, seg_end - seg_start, seg_prot)
                    .is_none()
                {
                    fault();
                }
            }
            // The host set SP_EL0 to the Linux entry stack, before any guest instruction.
            let sp: u64;
            asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack));
            sentry.initial_program_name(sp);
            let streams = read_u64(CONTROL_STREAMS);
            sentry.with_standard_links(
                streams as u8 & 7,
                (streams >> 8) as u8 & 7,
                (streams >> 16) as u8 & 7,
            );
            let (dir, dir_len) = (read_u64(CONTROL_DIR), read_u64(CONTROL_DIR + 8));
            if dir != 0 && dir_len != 0 {
                sentry.on_thread(0);
                sentry.at(clock_ticks());
                // The host found the folder in the image before the run started.
                if sentry.syscall(poet_vm_linux::nr::CHDIR, [dir, 0, 0, 0, 0, 0]) != Step::Return(0)
                {
                    fault();
                }
            }
        }
    }
}

/// Writes the result block for the host: the ticks and the read set's counts.
fn write_result(sentry: &Sentry<'static, GuestMemory>, start: u64, frequency: u64) {
    let reads = sentry.reads();
    write_u64(RESULT, MAGIC_RESULT);
    write_u64(RESULT + 8, start);
    write_u64(RESULT + 16, ticks());
    write_u64(RESULT + 24, frequency);
    write_u64(RESULT + 32, reads.numbers().count() as u64);
    write_u64(RESULT + 40, reads.miss_count() as u64);
    write_u64(RESULT + 48, reads.is_incomplete() as u64);
    write_u64(
        RESULT + 8 * counts::PEAK_WORD as u64,
        pool().peak_held() as u64,
    );
    // The counts of a counts build follow the flag; the host reads them only when set.
    write_u64(
        RESULT + 8 * counts::FLAG_WORD as u64,
        counts::ENABLED as u64,
    );
    if counts::ENABLED {
        #[cfg(feature = "counts")]
        {
            let peak = pool().peak_origins();
            counts::max(
                counts::POOL_PEAK_BLOCKS,
                peak.iter().copied().sum::<u32>() as u64,
            );
            for (i, &blocks) in peak.iter().enumerate() {
                counts::add(counts::PEAK_ORIGINS + i, u64::from(blocks));
            }
        }
        for i in 0..counts::COUNTERS.len() {
            write_u64(
                RESULT + 8 * (counts::FIRST_WORD + i) as u64,
                counts::read(i),
            );
        }
    }
}

/// Answers one system call. `frame` is the vectors' saved registers: x0 to x5 and x8 are the
/// call, and the answer goes in x0. Gives 0 when answered here, 1 when the host must answer, and
/// 2 after an `execve`, when the vectors restore every register from the frame.
#[unsafe(no_mangle)]
extern "C" fn sentry_svc(frame: *mut u64, irq: u64) -> u64 {
    // SAFETY: the vectors pass the frame they saved on this thread's stack, 32 words long.
    let f = unsafe { core::slice::from_raw_parts_mut(frame, FRAME_WORDS) };
    let args = [f[0], f[1], f[2], f[3], f[4], f[5]];
    let slot = slot();
    // x8 in an interrupted computation is arbitrary. Never dispatch or restart it as a call.
    let mut forced: Option<Step> = None;
    // Count each user call once, before signal return and any pipe retries.
    #[cfg(feature = "counts")]
    if irq == 0 {
        counts::add(counts::SVC, 1);
        let index = match f[8] {
            nr::CLOCK_GETTIME => 1,
            nr::GETTIMEOFDAY => 2,
            nr::GETTID => 3,
            nr::GETPID => 4,
            nr::GETPPID => 5,
            _ => 0,
        };
        if index != 0 {
            counts::add(counts::SVC + index, 1);
        }
    }
    if irq != 0 {
        if !signal_due(slot) {
            return 2;
        }
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
            fault();
        };
        note_space();
        sentry.on_thread(slot);
        forced = deliver_signal(sentry, f, u64::MAX, 0);
        if forced.is_none() {
            return 2;
        }
    } else if f[8] == nr::RT_SIGRETURN {
        return sigreturn(f, slot);
    }
    // A call that waits for a pipe is made again after the host's wait.
    loop {
        // The `TTBR0_EL1` a forked child starts with, found under the lock.
        let mut child_space = 0u64;
        let mut child_copy = None;
        // What the host carries out after the lock is let go: a thread to start, a wait, a sleep.
        let later = {
            let _guard = lock();
            #[cfg(feature = "counts")]
            if irq == 0 && matches!(f[8], nr::CLOCK_GETTIME | nr::GETTIMEOFDAY) {
                if let Some(guard) = &_guard {
                    counts::add(counts::CLOCK_LOCKS, 1);
                    counts::add(counts::CLOCK_WAIT_TICKS, guard.wait);
                }
            }
            let state = STATE.0.get();
            // SAFETY: under the lock (see `Cell`).
            let state = unsafe { &mut *state };
            let (start, frequency) = (state.start, state.frequency);
            let Some(sentry) = state.sentry() else {
                fault();
            };
            let space = note_space();
            sentry.on_thread(slot);
            // A thread of a process that ended ends without its call being answered; the
            // process's last thread frees its slot once the host has stopped it.
            let mut step = if forced.is_some() {
                forced.take().unwrap_or(Step::Return(0))
            } else if sentry.thread_ending(slot) {
                Step::ExitThread(ThreadExit {
                    status: 0,
                    clear_tid: 0,
                })
            } else {
                sentry.at(clock_ticks());
                #[cfg(feature = "counts")]
                DISPATCH.store(f[8], Ordering::Relaxed);
                let answer = sentry.syscall(f[8], args);
                #[cfg(feature = "counts")]
                DISPATCH.store(u64::MAX, Ordering::Relaxed);
                answer
            };
            // The layer asks for a spill: the host writes those pages to the layer's file
            // and maps them back, and the same call is made again, which nothing has changed yet.
            while let Step::Spill { first, count } = step {
                spill(first, count);
                step = sentry.syscall(f[8], args);
            }
            wake_waiters(sentry);
            // A signal due to this thread is delivered as the call returns: a handler's frame, or
            // the end of the process.
            if let Step::Return(value) = step {
                f[0] = value as u64;
                if sentry.signals_active() && sentry.signal_due() {
                    if let Some(fatal) = deliver_signal(sentry, f, f[8], args[0]) {
                        step = fatal;
                    }
                }
            }
            // A process's first thread runs on its parent's stack when it is given none.
            if let Step::Start(t) = &mut step {
                if (t.vfork || t.space.is_some()) && t.stack == 0 {
                    let sp: u64;
                    // SAFETY: reading SP_EL0, the program's stack pointer, has no effect.
                    unsafe { asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack)) };
                    t.stack = sp;
                }
            }
            match step {
                Step::Start(t) if back_as(stack_base(t.slot), STACK_ATTRS).is_none() => {
                    if let Some(copy) = sentry.memory_mut().child_copy.take() {
                        copy.abandon();
                    }
                    // No pool block for the thread's sentry stack: the slot is free again.
                    sentry.thread_failed(t.slot);
                    count_threads(sentry);
                    f[0] = (-errno::EAGAIN) as u64;
                    return 0;
                }
                Step::Return(_) => {}
                _ => count_threads(sentry),
            }
            match step {
                Step::Return(_) => {
                    // Memory the call freed may be due to go back to the host: one call each.
                    while let Some(release) = sentry.release_due() {
                        give_back(release);
                    }
                    return 0;
                }
                // The thread's own sentry stack was backed above, a pool block only EL1 reaches,
                // kept for the slot; the parent's registers are copied for the host.
                Step::Start(t) => {
                    // Until the host runs it, a stop of its process leaves its slot taken.
                    sentry.thread_starting(t.slot);
                    if let Some(id) = t.space {
                        child_space = sentry.memory().ttbr_of(id);
                        child_copy = sentry.memory_mut().child_copy.take();
                    }
                    let copy =
                        (CLONE_FRAMES + u64::from(t.slot) * (FRAME_WORDS as u64 * 8)) as *mut u64;
                    // SAFETY: the slot's frame lies in the sentry's block, below the tables.
                    unsafe { core::ptr::copy_nonoverlapping(f.as_ptr(), copy, FRAME_WORDS) };
                    step
                }
                Step::Spill { .. } | Step::ExecFailed => fault(),
                // A new program: the world has one thread, so nothing else runs meanwhile.
                Step::Exec(start) => {
                    exec_start(f, start);
                    return 2;
                }
                Step::Forward {
                    nr: call,
                    args: fwd,
                } => {
                    // The vectors forward the frame as it is, so a call the sentry changed on the
                    // way (`read` of `/dev/urandom` is `getrandom`, a write to a duplicate of
                    // descriptor 1 is a write to 1) must be written into it.
                    f[8] = call;
                    f[..6].copy_from_slice(&fwd);
                    if call == nr::EXIT_GROUP {
                        // The last thread's `exit` ends the world as `exit_group`: the
                        // vectors forward the frame, so it names the call the host must see.
                        f[8] = call;
                        f[0] = fwd[0];
                        write_result(sentry, start, frequency);
                        return 1;
                    }
                    // A write to descriptor 1 or 2 goes through the ring when the host turned it
                    // on. The host checks the request again; the sentry only chooses the route.
                    // The ring's thread reads the program's memory through the first space's
                    // tables, so a process in a space of its own writes through the host.
                    if state.ring_on
                        && space & ADDRESS == TABLES
                        && call == ring::WRITE
                        && (fwd[0] == 1 || fwd[0] == 2)
                        && fwd[2] <= ring::MAX_WRITE
                        && fwd[1] >= PROGRAM.0
                    {
                        if let Some(result) = ring_write(&mut state.ring_seq, fwd) {
                            f[0] = result;
                            return 0;
                        }
                    }
                    return 1;
                }
                other => other,
            }
        };
        if let (Step::Start(t), Some(copy)) = (&later, child_copy) {
            copy.finish(t.slot, child_space);
        }
        // A wait that the world's next timer cuts short is asked again, and the call then finds
        // the timer's signal.
        if let Step::Block(w) = later {
            host_wait(w.addr, w.value, w.bitset, alarm_capped(w.timeout_ns).0);
            continue;
        }
        // A wait that involves links waits on the host's streams too, then the call is asked
        // again.
        if let Step::BlockLinks { wait, read, write } = later {
            let limit = alarm_capped(wait.timeout_ns).0;
            let answer = host_link_call(
                poet_vm_linux::link::op::WAIT,
                [
                    read,
                    write,
                    wait.addr,
                    u64::from(wait.value),
                    limit.unwrap_or(u64::MAX),
                ],
            );
            if let Some(ns) = limit.filter(|_| answer as i64 == -errno::ETIMEDOUT) {
                pass_time(ns);
            }
            continue;
        }
        if let Step::ExitProcess(e) = later {
            // The process's other threads are stopped by the host, then their slots are free; this
            // thread ends last.
            if e.stop != 0 {
                host_thread_call(4, [e.stop, 0, 0, 0]);
                free_slots(slot, e.stop);
            }
            host_thread_call(3, [0, 0, 0, 0]);
            fault();
        }
        // Other processes ended by a signal: their threads stop, then their slots are free.
        if let Step::Stop(mask) = later {
            host_thread_call(4, [mask, 0, 0, 0]);
            free_slots(slot, mask);
            f[0] = 0;
            return 0;
        }
        f[0] = match later {
            Step::Start(t) => match start_thread(t, child_space) {
                0 => {
                    thread_started(t.slot);
                    // The parent of a new process asks its call again, and waits for the child to
                    // let go.
                    if t.vfork {
                        continue;
                    }
                    t.tid as u64
                }
                refused => {
                    let _guard = lock();
                    // SAFETY: under the lock (see `Cell`).
                    if let Some(sentry) = unsafe { (*STATE.0.get()).sentry() } {
                        sentry.thread_failed(t.slot);
                        wake_waiters(sentry);
                        count_threads(sentry);
                    }
                    refused
                }
            },
            // A wait that a signal ended with none due is a wake the program may see.
            Step::Wait(w) => futex_wait(slot, w),
            Step::Wake(w) => {
                host_thread_call(1, [w.addr, u64::from(w.count), u64::from(w.bitset), 0])
            }
            Step::Sleep(ns) => sleep(slot, ns),
            Step::ExitThread(e) => {
                host_thread_call(3, [e.status as u64, e.clear_tid, 0, 0]);
                // The host never runs an ended thread again.
                fault();
            }
            _ => fault(),
        };
        // A signal due as a wait ends, or a call that went to the host and back, is delivered here;
        // one that ends the process is carried out by the loop's next turn.
        if signal_due(slot) {
            let _guard = lock();
            let state = STATE.0.get();
            // SAFETY: under the lock (see `Cell`).
            if let Some(sentry) = unsafe { (*state).sentry() } {
                note_space();
                sentry.on_thread(slot);
                if let Some(fatal) = deliver_signal(sentry, f, f[8], args[0]) {
                    forced = Some(fatal);
                    continue;
                }
            }
        }
        return 0;
    }
}

/// Names pool block `block`, zeroed after the lock, for the program's fault on `far`, with the
/// lock taken again: unless the thread's process ended, the address is no longer mapped, its
/// protections changed, or another thread backed the slot meanwhile, when the block goes back.
#[inline(never)]
fn finish_fault(far: u64, block: u64, attrs: u64) -> u64 {
    let guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        free_block(block as u32);
        return 1;
    };
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        free_block(block as u32);
        drop(guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    if sentry.prot_at(far).map_or(true, |p| p == 0) {
        free_block(block as u32);
        return 1;
    }
    let expected = sentry
        .block_prot(far / BLOCK * BLOCK)
        .map(|bp| block_attrs(u64::from(bp)));
    let Some(e) = entry(far, true) else {
        free_block(block as u32);
        return 1;
    };
    if read_entry(e as u64) & 0b11 != 0b00 || far < BLOCK || expected != Some(attrs) {
        free_block(block as u32);
        return 0;
    }
    name_block(e, block, attrs, far / BLOCK * BLOCK);
    0
}

/// Names pool block `copy`, a copy of block `source` made after the lock, for the program's write
/// fault on `far`, with the lock taken again: unless the thread's process ended, the entry no
/// longer is `desc`, the source was freed (and may have been used again), or a `fork` was made
/// (another thread may have taken the block over, written it, and the `fork` marked it shared
/// again), when the copy goes back and the write runs again. Gives what `sentry_abort` gives.
#[inline(never)]
fn finish_copy(far: u64, source: u64, copy: u64, desc: u64, seen: Seen) -> u64 {
    // The source's pin goes before the lock is taken: a vCPU that frees the source waits for it
    // while it holds the lock.
    PINS[source as usize].fetch_sub(1, Ordering::Release);
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        free_block(copy as u32);
        return 1;
    };
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        free_block(copy as u32);
        drop(_guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    let moved = Seen::of(source) != seen;
    let Some(e) = entry(far, false).filter(|&e| !moved && read_entry(e as u64) == desc) else {
        counts::add(counts::BLOCK_COPIES_DROPPED, 1);
        free_block(copy as u32);
        return 0;
    };
    name_copy(e, far, desc, copy);
    free_block(source as u32);
    0
}

/// Called by the vectors for an abort from the program: a translation fault on an
/// address the program has mapped is backed, and a write to a block a `fork` shares is given a
/// block of its own or the block alone; the program goes on (0). A memory fault with a caught
/// `SIGSEGV` handler enters that handler (2). Anything else is the program's fault, which ends
/// the run (1).
#[unsafe(no_mangle)]
extern "C" fn sentry_abort(esr: u64, far: u64, frame: *mut u64) -> u64 {
    let ec = esr >> 26;
    let is_exec = ec == 0x20;
    let is_data = ec == 0x24;
    if !(is_data || is_exec) {
        return 1;
    }
    // SAFETY: `frame` is the 32-word register frame saved on the sentry's stack by `vectors.S`.
    let f = unsafe { core::slice::from_raw_parts_mut(frame, 32) };
    let is_write = is_data && esr & (1 << 6) != 0;
    let dfsc_class = (esr & 0x3f) >> 2;
    let translation = dfsc_class == 1;
    // A permission fault of any level, from a data access that writes (WnR).
    let shared_write = is_write && dfsc_class == 3;
    let guard = lock();
    let state = STATE.0.get();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*state).sentry() }) else {
        return 1;
    };
    // The memory is the faulting thread's process's, in its space.
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        drop(guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    if !(translation || shared_write) {
        return deliver_fault(sentry, f, far, dfsc_class == 3);
    }
    let Some(prot_bits) = sentry.prot_at(far).map(u64::from) else {
        return deliver_fault(sentry, f, far, false);
    };
    if prot_bits == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    if is_exec && prot_bits & prot::EXEC == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    if is_write && prot_bits & prot::WRITE == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    let t0 = counts::now();
    let done = if translation {
        let block_va = far / BLOCK * BLOCK;
        // Only while holding the lock, including the fallback through back_as.
        #[cfg(feature = "counts")]
        pool().set_context(sentry.fault_origin(far));
        let (attrs, backing) = if let Some(bp) = sentry.block_prot(block_va) {
            let bp = u64::from(bp);
            if bp & prot::WRITE == 0 {
                RO_LIVE.store(true, Ordering::Relaxed);
            }
            let attrs = block_attrs(bp);
            (attrs, back_fault_with(far, attrs))
        } else {
            let res = if let Some(e) = entry(block_va, true) {
                let desc = read_entry(e as u64);
                if desc & 0b11 == 0 {
                    if let Some(l3) = ensure_l3(block_va) {
                        let rw = prot::READ | prot::WRITE;
                        for i in 0..512u64 {
                            let va = block_va + i * PAGE;
                            let hint = match sentry.prot_at(va).map(u64::from) {
                                None | Some(0) => GUARD,
                                Some(p) if p == rw => 0,
                                Some(p) => {
                                    if p & prot::WRITE == 0 {
                                        RO_LIVE.store(true, Ordering::Relaxed);
                                    }
                                    PROT_HINT | prot_extra(p)
                                }
                            };
                            write_entry(l3 + i * 8, hint);
                        }
                        // SAFETY: publish L3 hints before filling the slot.
                        unsafe { asm!("dsb ishst", "isb", options(nostack)) };
                        back(far)
                    } else {
                        None
                    }
                } else if desc & 0b11 == BLOCK_DESC {
                    // Another thread or syscall already backed this slot as a 2 MiB block while
                    // we waited for the lock. Split it into L3 without discarding the live pool
                    // block, then enforce per-page protections in place.
                    if let Some(l3) = ensure_l3(block_va) {
                        let mut stale = [0u64; 8];
                        let mut sync_exec = false;
                        for i in 0..512u64 {
                            let va = block_va + i * PAGE;
                            let pe = l3 + i * 8;
                            let old = read_entry(pe);
                            let p = sentry.prot_at(va).map(u64::from).unwrap_or(0);
                            let new = if p == 0 {
                                (old & (ADDRESS | FILE | COW)) | GUARD
                            } else {
                                if p & prot::WRITE == 0 {
                                    RO_LIVE.store(true, Ordering::Relaxed);
                                }
                                let cow = old & COW;
                                let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                                (old & ADDRESS) | page_attrs(p) | ro_cow
                            };
                            if new != old {
                                write_entry(pe, new);
                                if old & 0b11 == PAGE_DESC {
                                    stale[(i / 64) as usize] |= 1 << (i % 64);
                                }
                                if new & 0b11 == PAGE_DESC && new & UXN == 0 {
                                    sync_exec = true;
                                }
                            }
                        }
                        if stale.iter().any(|&w| w != 0) {
                            forget_pages(block_va, &stale);
                        } else {
                            // SAFETY: publish updated L3 entries to the walker.
                            unsafe { asm!("dsb ishst", "isb", options(nostack)) };
                        }
                        if sync_exec {
                            for i in 0..512u64 {
                                let pdesc = read_entry(l3 + i * 8);
                                if pdesc & 0b11 == PAGE_DESC && pdesc & UXN == 0 {
                                    sync_code_range(block_va + i * PAGE, PAGE as usize);
                                }
                            }
                        }
                        Some(())
                    } else {
                        None
                    }
                } else {
                    back(far)
                }
            } else {
                None
            };
            (PROGRAM_ATTRS, Backing::Done(res))
        };
        #[cfg(feature = "counts")]
        pool().set_context(Origin::Call);
        match backing {
            Backing::Done(done) => done,
            Backing::Zero(block) => {
                counts::add(counts::FAULTS, 1);
                counts::max(counts::POOL_PEAK_BLOCKS, pool().count_used() as u64);
                drop(guard);
                // The block is this vCPU's alone: no entry names it, and no other vCPU frees it.
                zero_block(block, true);
                return finish_fault(far, block, attrs);
            }
        }
    } else {
        match writable_fault(far) {
            Writing::Done(done) => done,
            Writing::Copy {
                source,
                copy,
                desc,
                seen,
            } => {
                counts::add(counts::FAULTS, 1);
                counts::add(counts::BLOCK_COPIES_OUTSIDE, 1);
                drop(guard);
                // The copy is this vCPU's alone: no entry names it, and the source is pinned.
                copy_block(source, copy);
                return finish_copy(far, source, copy, desc, seen);
            }
        }
    };
    counts::add(counts::FAULTS, 1);
    counts::add(counts::FAULT_TICKS, counts::now().wrapping_sub(t0));
    counts::max(counts::POOL_PEAK_BLOCKS, pool().count_used() as u64);
    if done.is_none() {
        let pool = pool();
        if pool.count_used() >= pool.blocks() {
            write_u64(CONTROL_MEMORY_OUT, 1);
        }
        return 1;
    }
    0
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fault()
}
