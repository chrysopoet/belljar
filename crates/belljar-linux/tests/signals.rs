//! Signals: the actions and masks a program sets, `kill` and `tgkill`, a handler's frame
//! and `rt_sigreturn`, the default actions, and a wait that a signal cuts short. The memory is one
//! slice, so these tests see the registers and the frame; that a handler runs on the hypervisor is
//! tested there.

mod rig;

use belljar_linux::{Delivery, Memory, ProcessExit, Regs, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const SIGUSR1: u64 = 10;
const SIGPIPE: u64 = 13;
const SIGTERM: u64 = 15;
const SIGKILL: u64 = 9;
const SIGCHLD: u64 = 17;
const SIGSTOP: u64 = 19;
const SIG_IGN: u64 = 1;
const SA_RESTART: u64 = 0x1000_0000;
const SA_ONSTACK: u64 = 0x0800_0000;
const SA_NODEFER: u64 = 0x4000_0000;
const SA_RESETHAND: u64 = 0x8000_0000;
const HANDLER: u64 = PROGRAM_BASE + 0x100;
const RESTORER: u64 = PROGRAM_BASE + 0x200;
const SP: u64 = STACK.1 - 0x1000;
const VFORK: u64 = 0x100 | 0x4000 | 17;
const CHILD_STACK: u64 = STACK.0 + 0x8000;

#[test]
fn timed_wait_consumes_one_matching_signal_and_keeps_the_mask() {
    let mut rig = Rig::new();
    let mask = 1u64 << (SIGUSR1 - 1);
    let set = rig.put(&mask.to_le_bytes());
    let info = rig.put(&[0xaa; 128]);
    let zero = rig.put(&[0; 16]);
    let invalid = rig.put(&[0xff; 16]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [0, set, 0, 8, 0, 0]), 0);
    let wait =
        |s: &mut S<'_>, time, size| ret(s, nr::RT_SIGTIMEDWAIT, [set, info, time, size, 0, 0]);
    assert_eq!(wait(&mut s, zero, 4), -errno::EINVAL);
    assert_eq!(wait(&mut s, invalid, 8), -errno::EINVAL);
    assert_eq!(wait(&mut s, zero, 8), -errno::EAGAIN);
    assert!(matches!(
        s.syscall(nr::RT_SIGTIMEDWAIT, [set, info, 0, 8, 0, 0]),
        Step::Block(_)
    ));
    assert_eq!(tgkill(&mut s, 1, SIGUSR1), Step::Return(0));
    assert_eq!(s.interrupt_due(), Some(0));
    s.on_thread(0);
    assert_eq!(wait(&mut s, 0, 8), SIGUSR1 as i64);
    assert_eq!(word(&s, info), SIGUSR1);
    assert_eq!(word(&s, info + 8) as i32, -6);
    assert_eq!(word(&s, info + 16), 1);
    assert_eq!(word(&s, info + 120), 0);
    assert_eq!(wait(&mut s, zero, 8), -errno::EAGAIN);
    assert_eq!(mask_of(&mut s, info), mask);
}

#[test]
fn timed_wait_keeps_its_deadline_on_a_spurious_wake_then_accepts_a_process_signal() {
    let mut rig = Rig::new();
    let set = rig.put(&(1u64 << (SIGUSR1 - 1)).to_le_bytes());
    let limit = rig.put(&1u128.to_le_bytes());
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [0, set, 0, 8, 0, 0]), 0);
    let wait = [set, 0, limit, 8, 0, 0];
    for (tick, left) in [(0, 1_000_000_000), (12_000_000, 500_000_000)] {
        s.on_thread(0);
        s.at(tick);
        let Step::Block(block) = s.syscall(nr::RT_SIGTIMEDWAIT, wait) else {
            panic!("expected a finite wait");
        };
        assert_eq!(block.timeout_ns, Some(left));
    }
    s.on_thread(0);
    s.at(24_000_000);
    assert_eq!(ret(&mut s, nr::RT_SIGTIMEDWAIT, wait), -errno::EAGAIN);
    assert_eq!(word(&s, limit), 1);
    assert_eq!(ret(&mut s, nr::KILL, [1, SIGUSR1, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::RT_SIGTIMEDWAIT, wait), SIGUSR1 as i64);
}
/// The offsets of Linux's aarch64 `rt_sigframe`.
const UC: u64 = 128;
const MCONTEXT: u64 = UC + 176;

/// `rt_sigaction(sig, {handler, flags, restorer, mask}, 0, 8)`.
fn handle(s: &mut S<'_>, rig_at: u64, sig: u64, handler: u64, flags: u64, mask: u64) -> i64 {
    let mut act = Vec::new();
    for w in [handler, flags, RESTORER, mask] {
        act.extend(w.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(rig_at, 32)
        .unwrap()
        .copy_from_slice(&act);
    ret(s, nr::RT_SIGACTION, [sig, rig_at, 0, 8, 0, 0])
}

#[test]
fn a_handler_set_with_no_restorer_still_returns_through_the_frames_code() {
    // glibc on aarch64 gives `sa_restorer` 0: the action is {handler, flags, 0, mask}.
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let mut act = Vec::new();
    for w in [HANDLER, 0, 0, 0] {
        act.extend(w.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(at, 32)
        .unwrap()
        .copy_from_slice(&act);
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [SIGUSR1, at, 0, 8, 0, 0]), 0);
    s.on_thread(0);
    assert_eq!(tgkill(&mut s, 1, SIGUSR1), Step::Return(0));
    let mut r = regs();
    let saved = r;
    assert_eq!(s.deliver(&mut r, nr::TGKILL, 1), Delivery::Handled);
    assert_eq!(r.pc, HANDLER);
    let mut back = r;
    assert!(s.sigreturn(&mut back));
    assert_eq!((back.sp, back.pc), (saved.sp, saved.pc));
}

fn word(s: &S<'_>, at: u64) -> u64 {
    u64::from_le_bytes(s.memory().bytes(at, 8).unwrap().try_into().unwrap())
}

fn mask_of(s: &mut S<'_>, scratch: u64) -> u64 {
    assert_eq!(ret(s, nr::RT_SIGPROCMASK, [0, 0, scratch, 8, 0, 0]), 0);
    word(s, scratch)
}

fn regs() -> Regs {
    let mut r = Regs::default();
    for (i, x) in r.x.iter_mut().enumerate() {
        *x = 0x1000 + i as u64;
    }
    r.sp = SP;
    r.pc = PROGRAM_BASE + 0x44;
    r.pstate = 0x6000_03c0;
    r
}

fn tgkill(s: &mut S<'_>, tid: i64, sig: u64) -> Step {
    s.syscall(nr::TGKILL, [1, tid as u64, sig, 0, 0, 0])
}

#[test]
fn an_action_is_kept_and_read_back_and_two_signals_cannot_be_caught() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let old = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, SA_RESTART, 1 << 4), 0);
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [SIGUSR1, 0, old, 8, 0, 0]), 0);
    assert_eq!(word(&s, old), HANDLER);
    assert_eq!(word(&s, old + 8), SA_RESTART);
    assert_eq!(word(&s, old + 16), RESTORER);
    assert_eq!(word(&s, old + 24), 1 << 4);
    for sig in [SIGKILL, SIGSTOP] {
        assert_eq!(handle(&mut s, at, sig, HANDLER, 0, 0), -errno::EINVAL);
    }
    for sig in [0, 65] {
        assert_eq!(
            ret(&mut s, nr::RT_SIGACTION, [sig, 0, old, 8, 0, 0]),
            -errno::EINVAL
        );
    }
}

#[test]
fn a_mask_is_changed_by_how_and_never_holds_kill_or_stop() {
    let mut rig = Rig::new();
    let set = rig.put(&[0; 8]);
    let old = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let put = |s: &mut S<'_>, v: u64| {
        s.memory_mut()
            .bytes_mut(set, 8)
            .unwrap()
            .copy_from_slice(&v.to_le_bytes());
    };
    put(&mut s, 0b1010 | 1 << 8 | 1 << 18);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [0, set, old, 8, 0, 0]), 0);
    assert_eq!(word(&s, old), 0);
    assert_eq!(
        mask_of(&mut s, old),
        0b1010,
        "SIGKILL and SIGSTOP are not blocked"
    );
    put(&mut s, 0b0010);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [1, set, 0, 8, 0, 0]), 0);
    assert_eq!(mask_of(&mut s, old), 0b1000, "unblocked");
    put(&mut s, 0b0100);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [2, set, 0, 8, 0, 0]), 0);
    assert_eq!(mask_of(&mut s, old), 0b0100, "set");
}

#[test]
fn an_alternate_stack_is_kept_and_must_be_big_enough() {
    let mut rig = Rig::new();
    let mut ss = Vec::new();
    for w in [0x4100_0000u64, 0, 16384] {
        ss.extend(w.to_le_bytes());
    }
    let new = rig.put(&ss);
    let old = rig.put(&[0; 24]);
    let small = {
        let mut b = Vec::new();
        for w in [0x4100_0000u64, 0, 100] {
            b.extend(w.to_le_bytes());
        }
        rig.put(&b)
    };
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::SIGALTSTACK, [small, 0, 0, 0, 0, 0]),
        -errno::ENOMEM
    );
    assert_eq!(ret(&mut s, nr::SIGALTSTACK, [new, old, 0, 0, 0, 0]), 0);
    assert_eq!(word(&s, old + 8), 2, "disabled before");
    assert_eq!(ret(&mut s, nr::SIGALTSTACK, [0, old, 0, 0, 0, 0]), 0);
    assert_eq!(word(&s, old), 0x4100_0000);
    assert_eq!(word(&s, old + 16), 16384);
    assert_eq!(word(&s, old + 8) & 0xffff_ffff, 0, "enabled");
}

#[test]
fn a_signal_to_oneself_runs_its_handler_on_a_frame_and_sigreturn_undoes_it() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let scratch = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 1 << 4), 0);
    s.on_thread(0);
    assert_eq!(tgkill(&mut s, 1, SIGUSR1), Step::Return(0));
    assert!(s.signal_due());
    let mut r = regs();
    r.x[0] = 0;
    let saved = r;
    assert_eq!(s.deliver(&mut r, nr::TGKILL, 1), Delivery::Handled);
    assert_eq!((r.x[0], r.pc), (SIGUSR1, HANDLER));
    // The handler returns to the sentry's own code in the frame, whatever `sa_restorer` says.
    assert_eq!(r.x[30], r.x[29] + 16, "above the frame record");
    assert_eq!(
        s.memory().bytes(r.x[30], 8).unwrap(),
        [0x68, 0x11, 0x80, 0xd2, 0x01, 0x00, 0x00, 0xd4],
        "mov x8, #139; svc #0"
    );
    assert_eq!(r.sp % 16, 0);
    assert!(r.sp < SP - 600, "the frame is below the stack");
    assert_eq!((r.x[1], r.x[2]), (r.sp, r.sp + UC), "siginfo and ucontext");
    let vectors = r.sp + MCONTEXT + 288;
    assert_eq!(word(&s, vectors), (528 << 32) | 0x4650_8001);
    assert_eq!(word(&s, vectors + 528), 0, "end of context records");
    assert_eq!(word(&s, r.sp) & 0xffff_ffff, SIGUSR1, "si_signo");
    let info = s.memory().bytes(r.sp + 8, 4).unwrap();
    assert_eq!(i32::from_le_bytes(info.try_into().unwrap()), -6, "SI_TKILL");
    let pid = s.memory().bytes(r.sp + 16, 4).unwrap();
    assert_eq!(u32::from_le_bytes(pid.try_into().unwrap()), 1, "the sender");
    // The context holds the registers as they were, and the frame record chains the frames.
    assert_eq!(word(&s, r.sp + MCONTEXT + 8 + 8 * 5), saved.x[5]);
    assert_eq!(word(&s, r.sp + MCONTEXT + 256), saved.sp);
    assert_eq!(word(&s, r.sp + MCONTEXT + 264), saved.pc);
    assert_eq!(word(&s, r.sp + MCONTEXT + 272), saved.pstate);
    assert_eq!(r.x[29] % 16, 0);
    assert_eq!(word(&s, r.x[29]), saved.x[29], "the caller's frame pointer");
    // The handler runs with its mask and the signal blocked.
    assert_eq!(mask_of(&mut s, scratch), 1 << 4 | 1 << (SIGUSR1 - 1));
    assert!(!s.signal_due());

    // The handler returns through the restorer: rt_sigreturn.
    let mut back = r;
    back.pstate = 0x3c0;
    assert!(s.sigreturn(&mut back));
    assert_eq!((back.sp, back.pc), (saved.sp, saved.pc));
    assert_eq!(back.x, saved.x);
    assert_eq!(
        back.pstate, 0x6000_03c0,
        "the flags come back, the mode stays the program's"
    );
    assert_eq!(mask_of(&mut s, scratch), 0, "the mask is back");
}

#[test]
fn a_frame_sets_no_mask_for_nodefer_and_resets_the_action_for_resethand() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let scratch = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(
        handle(&mut s, at, SIGUSR1, HANDLER, SA_NODEFER | SA_RESETHAND, 0),
        0
    );
    tgkill(&mut s, 1, SIGUSR1);
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::TGKILL, 0), Delivery::Handled);
    assert_eq!(
        mask_of(&mut s, scratch),
        0,
        "SA_NODEFER: the signal is not blocked"
    );
    let old = rig_old(&mut s, scratch);
    assert_eq!(old, 0, "SA_RESETHAND: back to the default");
}

fn rig_old(s: &mut S<'_>, scratch: u64) -> u64 {
    assert_eq!(ret(s, nr::RT_SIGACTION, [SIGUSR1, 0, scratch, 8, 0, 0]), 0);
    word(s, scratch)
}

#[test]
fn a_handler_runs_on_the_alternate_stack_when_it_asks() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let mut ss = Vec::new();
    for w in [0x4100_0000u64, 0, 16384] {
        ss.extend(w.to_le_bytes());
    }
    let alt = rig.put(&ss);
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::SIGALTSTACK, [alt, 0, 0, 0, 0, 0]), 0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, SA_ONSTACK, 0), 0);
    tgkill(&mut s, 1, SIGUSR1);
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::TGKILL, 0), Delivery::Handled);
    assert!(
        (0x4100_0000..0x4100_4000).contains(&r.sp),
        "on the alternate stack: {:#x}",
        r.sp
    );
}

#[test]
fn a_call_cut_short_restarts_only_with_sa_restart_and_only_for_calls_that_restart() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    s.on_thread(0);
    for (flags, call, restarts) in [
        (SA_RESTART, nr::READ, true),
        (0, nr::READ, false),
        (SA_RESTART, nr::FUTEX, false),
    ] {
        assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, flags, 0), 0);
        tgkill(&mut s, 1, SIGUSR1);
        let mut r = regs();
        r.x[0] = (-errno::EINTR) as u64;
        let pc = r.pc;
        assert_eq!(s.deliver(&mut r, call, 77), Delivery::Handled);
        let saved_pc = word(&s, r.sp + MCONTEXT + 264);
        let saved_x0 = word(&s, r.sp + MCONTEXT + 8);
        if restarts {
            assert_eq!((saved_pc, saved_x0), (pc - 4, 77), "the call is made again");
        } else {
            assert_eq!((saved_pc, saved_x0), (pc, (-errno::EINTR) as u64));
        }
        let mut back = r;
        assert!(s.sigreturn(&mut back));
    }
}

#[test]
fn an_ignored_signal_is_discarded_and_a_blocked_one_waits_until_it_is_not() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let set = rig.put(&1u64.to_le_bytes().map(|_| 0));
    let pending = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, SIG_IGN, 0, 0), 0);
    tgkill(&mut s, 1, SIGUSR1);
    assert!(!s.signal_due(), "ignored");
    // SIGCHLD's default is to ignore it too.
    assert_eq!(
        s.syscall(nr::KILL, [1, SIGCHLD, 0, 0, 0, 0]),
        Step::Return(0)
    );
    assert!(!s.signal_due());

    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    s.memory_mut()
        .bytes_mut(set, 8)
        .unwrap()
        .copy_from_slice(&(1u64 << 9).to_le_bytes());
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [0, set, 0, 8, 0, 0]), 0);
    tgkill(&mut s, 1, SIGUSR1);
    assert!(!s.signal_due(), "blocked");
    assert_eq!(ret(&mut s, nr::RT_SIGPENDING, [pending, 8, 0, 0, 0, 0]), 0);
    assert_eq!(word(&s, pending), 1 << 9);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [1, set, 0, 8, 0, 0]), 0);
    assert!(s.signal_due(), "unblocked");
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::RT_SIGPROCMASK, 0), Delivery::Handled);
}

#[test]
fn a_signal_whose_default_ends_the_world_gives_128_plus_its_number() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::KILL, [1, SIGTERM, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [128 + SIGTERM, 0, 0, 0, 0, 0]
        }
    );
    assert_eq!(
        s.syscall(nr::KILL, [1, 0, 0, 0, 0, 0]),
        Step::Return(0),
        "0 only asks"
    );
    assert_eq!(
        s.syscall(nr::KILL, [99, SIGTERM, 0, 0, 0, 0]),
        Step::Return(-errno::ESRCH)
    );
    assert_eq!(
        s.syscall(nr::KILL, [1, 65, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        s.syscall(nr::TGKILL, [1, 77, SIGTERM, 0, 0, 0]),
        Step::Return(-errno::ESRCH)
    );
}

/// A process started by `vfork`, that has called `execve`: its slot and PID.
fn child(rig_path: u64, buf: u64, argv: u64, len: usize, s: &mut S<'_>) -> (u32, i64) {
    write_file(s, rig_path, buf, len, 0o755);
    s.on_thread(0);
    let Step::Start(t) = s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) else {
        panic!("vfork");
    };
    s.on_thread(t.slot);
    exec(s, rig_path, argv, 0).expect("execve");
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]),
        Step::Return(t.tid)
    );
    (t.slot, t.tid)
}

fn with_program(rig: &mut Rig) -> (u64, u64, u64, usize) {
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    (buf, path, argv, program.len())
}

#[test]
fn a_signal_ends_another_process_at_once_and_its_parent_reads_the_signal_from_wait4() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let status = rig.put(&[0xff; 4]);
    let mut s = rig.sentry();
    let (slot, pid) = child(path, buf, argv, len, &mut s);
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::KILL, [pid as u64, SIGKILL, 0, 0, 0, 0]),
        Step::Stop(1 << slot)
    );
    s.free_slots(1 << slot);
    assert_eq!(
        s.syscall(nr::WAIT4, [pid as u64, status, 0, 0, 0, 0]),
        Step::Return(pid)
    );
    let st = u32::from_le_bytes(s.memory().bytes(status, 4).unwrap().try_into().unwrap());
    assert_eq!(st, SIGKILL as u32, "WIFSIGNALED, WTERMSIG 9");
    assert_eq!(s.threads(), 1);
}

#[test]
fn a_process_that_kills_itself_ends_with_the_signal() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let status = rig.put(&[0xff; 4]);
    let mut s = rig.sentry();
    let (slot, pid) = child(path, buf, argv, len, &mut s);
    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::KILL, [pid as u64, SIGTERM, 0, 0, 0, 0]),
        Step::ExitProcess(ProcessExit {
            status: 128 + SIGTERM as i32,
            stop: 0
        })
    );
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::WAIT4, [pid as u64, status, 0, 0, 0, 0]),
        Step::Return(pid)
    );
    let st = u32::from_le_bytes(s.memory().bytes(status, 4).unwrap().try_into().unwrap());
    assert_eq!(st, SIGTERM as u32);
}

#[test]
fn a_child_that_ends_signals_its_parent_only_when_it_has_a_handler() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let (slot, _) = child(path, buf, argv, len, &mut s);
    s.on_thread(slot);
    s.syscall(nr::EXIT_GROUP, [3, 0, 0, 0, 0, 0]);
    s.on_thread(0);
    assert!(!s.signal_due(), "the default ignores SIGCHLD");

    // Now with a handler: a second child.
    assert_eq!(handle(&mut s, at, SIGCHLD, HANDLER, 0, 0), 0);
    let (slot2, pid2) = {
        let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
        let _ = program;
        s.on_thread(0);
        let Step::Start(t) = s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) else {
            panic!("vfork");
        };
        (t.slot, t.tid)
    };
    s.on_thread(slot2);
    s.syscall(nr::EXIT_GROUP, [5, 0, 0, 0, 0, 0]);
    s.on_thread(0);
    assert!(s.signal_due());
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::WAIT4, 0), Delivery::Handled);
    assert_eq!(r.x[0], SIGCHLD);
    let code = s.memory().bytes(r.sp + 8, 4).unwrap();
    assert_eq!(
        i32::from_le_bytes(code.try_into().unwrap()),
        1,
        "CLD_EXITED"
    );
    let from = s.memory().bytes(r.sp + 16, 4).unwrap();
    assert_eq!(
        i64::from(u32::from_le_bytes(from.try_into().unwrap())),
        pid2
    );
    let value = s.memory().bytes(r.sp + 24, 4).unwrap();
    assert_eq!(
        u32::from_le_bytes(value.try_into().unwrap()),
        5,
        "si_status"
    );
}

#[test]
fn a_write_to_a_pipe_with_no_reader_is_epipe_after_a_sigpipe_that_may_be_ignored() {
    let mut rig = Rig::new();
    let fds = rig.put(&[0; 8]);
    let data = rig.put(b"x");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::PIPE2, [fds, 0, 0, 0, 0, 0]), 0);
    let rd = u32::from_le_bytes(s.memory().bytes(fds, 4).unwrap().try_into().unwrap());
    let wr = u32::from_le_bytes(s.memory().bytes(fds + 4, 4).unwrap().try_into().unwrap());
    assert_eq!(ret(&mut s, nr::CLOSE, [u64::from(rd), 0, 0, 0, 0, 0]), 0);
    assert_eq!(handle(&mut s, at, SIGPIPE, SIG_IGN, 0, 0), 0);
    assert_eq!(
        ret(&mut s, nr::WRITE, [u64::from(wr), data, 1, 0, 0, 0]),
        -32
    );
    assert!(!s.signal_due());
    // With a handler, the write still answers EPIPE, and the handler runs on its return.
    assert_eq!(handle(&mut s, at, SIGPIPE, HANDLER, 0, 0), 0);
    assert_eq!(
        ret(&mut s, nr::WRITE, [u64::from(wr), data, 1, 0, 0, 0]),
        -32
    );
    assert!(s.signal_due());
    let mut r = regs();
    r.x[0] = (-32i64) as u64;
    assert_eq!(s.deliver(&mut r, nr::WRITE, 0), Delivery::Handled);
    assert!(s.sigreturn(&mut r));
    // By default the write ends the process (the world's, here).
    assert_eq!(handle(&mut s, at, SIGPIPE, 0, 0, 0), 0);
    assert_eq!(
        s.syscall(nr::WRITE, [u64::from(wr), data, 1, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [128 + SIGPIPE, 0, 0, 0, 0, 0]
        }
    );
}

#[test]
fn a_wait_is_cut_short_by_a_signal_and_a_call_that_would_wait_finds_it_first() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let at = rig.put(&[0; 32]);
    let status = rig.put(&[0; 4]);
    let mut s = rig.sentry();
    let (slot, pid) = child(path, buf, argv, len, &mut s);
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    // The parent waits for its running child.
    let Step::Block(_) = s.syscall(nr::WAIT4, [u64::MAX, status, 0, 0, 0, 0]) else {
        panic!("a wait blocks");
    };
    // The child signals it: the host is told to cut the wait short.
    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::TGKILL, [1, 1, SIGUSR1, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(s.interrupt_due(), Some(0));
    assert_eq!(s.interrupt_due(), None);
    // The parent asks again, and finds the signal first.
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::WAIT4, [u64::MAX, status, 0, 0, 0, 0]),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    assert_eq!(s.deliver(&mut r, nr::WAIT4, 9), Delivery::Handled);
    // The handler still masks SIGUSR1 until sigreturn.
    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::TGKILL, [1, 1, SIGUSR1, 0, 0, 0]),
        Step::Return(0)
    );
    s.on_thread(0);
    let _ = pid;
    assert_eq!(s.interrupt_due(), None);
}

#[test]
fn a_poll_cut_short_by_a_signal_is_eintr_and_forgets_its_time() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let at = rig.put(&[0; 32]);
    let mut limit = [0u8; 16];
    limit[8..].copy_from_slice(&5_000_000u64.to_le_bytes());
    let limit = rig.put(&limit);
    let mut s = rig.sentry();
    let (slot, _pid) = child(path, buf, argv, len, &mut s);
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    // Nothing to poll, and a limit: the thread waits, and is recorded as waiting.
    let Step::Block(wait) = s.syscall(nr::PPOLL, [0, 0, limit, 0, 8, 0]) else {
        panic!("a poll with nothing ready waits");
    };
    assert!(wait.timeout_ns.is_some());
    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::TGKILL, [1, 1, SIGUSR1, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(s.interrupt_due(), Some(0));
    // Asked again, it finds the signal first.
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::PPOLL, [0, 0, limit, 0, 8, 0]),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    assert_eq!(s.deliver(&mut r, nr::PPOLL, 0), Delivery::Handled);
    // The next poll, with no limit, does not keep the old one.
    let Step::Block(wait) = s.syscall(nr::PPOLL, [0, 0, 0, 0, 8, 0]) else {
        panic!("a poll with nothing ready waits");
    };
    assert_eq!(wait.timeout_ns, None);
}

#[test]
fn execve_makes_caught_signals_default_again_and_keeps_ignored_ones() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let at = rig.put(&[0; 32]);
    let old = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    assert_eq!(handle(&mut s, at, SIGPIPE, SIG_IGN, 0, 0), 0);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [SIGUSR1, 0, old, 8, 0, 0]), 0);
    assert_eq!(word(&s, old), 0, "caught: the default again");
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [SIGPIPE, 0, old, 8, 0, 0]), 0);
    assert_eq!(word(&s, old), SIG_IGN, "ignored stays ignored");
}

#[test]
fn rt_sigreturn_refuses_a_stack_that_is_not_a_frame() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    s.on_thread(0);
    let mut r = regs();
    r.sp = SP + 8;
    assert!(!s.sigreturn(&mut r), "not aligned");
    r.sp = 0x10;
    assert!(!s.sigreturn(&mut r), "not the program's memory");
}

fn bit(sig: u64) -> u64 {
    1 << (sig - 1)
}

#[test]
fn sigsuspend_waits_with_its_mask_until_a_signal_and_the_handlers_return_gives_the_old_mask_back() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let at = rig.put(&[0; 32]);
    let scratch = rig.put(&[0; 8]);
    // The thread blocks SIGUSR1 and SIGTERM; it waits with SIGTERM alone blocked.
    let own = rig.put(&(bit(SIGUSR1) | bit(SIGTERM)).to_le_bytes());
    let during = rig.put(&bit(SIGTERM).to_le_bytes());
    let mut s = rig.sentry();
    let (slot, _pid) = child(path, buf, argv, len, &mut s);
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [2, own, 0, 8, 0, 0]), 0);
    let Step::Block(wait) = s.syscall(nr::RT_SIGSUSPEND, [during, 8, 0, 0, 0, 0]) else {
        panic!("sigsuspend with nothing due waits");
    };
    assert_eq!(wait.timeout_ns, None, "for ever");
    // SIGTERM, blocked in the wait, does not end it; SIGUSR1 does.
    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::KILL, [1, SIGTERM, 0, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(s.interrupt_due(), None, "a blocked signal leaves the wait");
    assert_eq!(
        s.syscall(nr::KILL, [1, SIGUSR1, 0, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(s.interrupt_due(), Some(0));
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::RT_SIGSUSPEND, [during, 8, 0, 0, 0, 0]),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    assert_eq!(
        s.deliver(&mut r, nr::RT_SIGSUSPEND, during),
        Delivery::Handled
    );
    // The frame keeps the thread's own mask; the handler runs with the wait's and its signal.
    assert_eq!(word(&s, r.sp + UC + 40), bit(SIGUSR1) | bit(SIGTERM));
    assert_eq!(mask_of(&mut s, scratch), bit(SIGTERM) | bit(SIGUSR1));
    let mut back = r;
    assert!(s.sigreturn(&mut back));
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1) | bit(SIGTERM));
    // SIGTERM is still pending and blocked: the world goes on.
    assert!(!s.signal_due());
}

#[test]
fn sigsuspend_with_a_signal_its_mask_lets_through_ends_at_once() {
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let scratch = rig.put(&[0; 8]);
    let own = rig.put(&bit(SIGUSR1).to_le_bytes());
    let none = rig.put(&0u64.to_le_bytes());
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [2, own, 0, 8, 0, 0]), 0);
    // Pending while blocked, as a shell's SIGCHLD is before it waits.
    assert_eq!(tgkill(&mut s, 1, SIGUSR1), Step::Return(0));
    assert!(!s.signal_due());
    assert_eq!(
        s.syscall(nr::RT_SIGSUSPEND, [none, 8, 0, 0, 0, 0]),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    assert_eq!(
        s.deliver(&mut r, nr::RT_SIGSUSPEND, none),
        Delivery::Handled
    );
    let mut back = r;
    assert!(s.sigreturn(&mut back));
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1));
}

#[test]
fn a_wait_mask_is_checked_and_given_back_when_the_call_returns_with_no_signal() {
    let mut rig = Rig::new();
    let scratch = rig.put(&[0; 32]);
    let own = rig.put(&bit(SIGUSR1).to_le_bytes());
    let during = rig.put(&bit(SIGTERM).to_le_bytes());
    let zero = rig.put(&[0; 16]);
    let mut s = rig.sentry();
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [2, own, 0, 8, 0, 0]), 0);
    assert_eq!(
        s.syscall(nr::RT_SIGSUSPEND, [during, 4, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        s.syscall(nr::RT_SIGSUSPEND, [8, 8, 0, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
    // A poll with a time of 0 and a mask returns at once, and the thread's own mask comes back.
    assert_eq!(
        s.syscall(nr::PPOLL, [0, 0, zero, during, 8, 0]),
        Step::Return(0)
    );
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1));
    assert_eq!(
        s.syscall(nr::PPOLL, [0, 0, zero, during, 7, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1));
    // pselect6 names its mask and its size in a pair: the same, through it.
    let pair = |s: &mut Sentry<'_, SliceMemory<'_>>, size: u64| {
        let mut b = during.to_le_bytes().to_vec();
        b.extend_from_slice(&size.to_le_bytes());
        s.memory_mut()
            .bytes_mut(scratch + 16, 16)
            .unwrap()
            .copy_from_slice(&b);
        scratch + 16
    };
    let p = pair(&mut s, 8);
    assert_eq!(
        s.syscall(nr::PSELECT6, [0, 0, 0, 0, zero, p]),
        Step::Return(0)
    );
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1));
    let p = pair(&mut s, 7);
    assert_eq!(
        s.syscall(nr::PSELECT6, [0, 0, 0, 0, zero, p]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        s.syscall(nr::PSELECT6, [0, 0, 0, 0, zero, 8]),
        Step::Return(-errno::EFAULT)
    );
    assert_eq!(mask_of(&mut s, scratch), bit(SIGUSR1));
}

/// The caller's word follows the slots that may have a signal due: it starts as the
/// sentry's, a signal sent to a thread sets its bit, and the check that finds nothing due once the
/// signal is delivered clears it.
#[test]
fn the_signal_word_follows_the_slots_that_may_have_a_signal_due() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let word = AtomicU64::new(u64::MAX);
    let mut rig = Rig::new();
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry().with_signal_word(&word);
    assert_eq!(word.load(Ordering::Acquire), 0);
    assert_eq!(handle(&mut s, at, SIGUSR1, HANDLER, 0, 0), 0);
    s.on_thread(0);
    assert!(!s.signal_due());
    assert_eq!(tgkill(&mut s, 1, SIGUSR1), Step::Return(0));
    assert_eq!(
        word.load(Ordering::Acquire) & 1,
        1,
        "the thread's bit is set"
    );
    assert!(s.signal_due());
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::TGKILL, 1), Delivery::Handled);
    assert!(!s.signal_due());
    assert_eq!(
        word.load(Ordering::Acquire),
        0,
        "and cleared once nothing is due"
    );
}
