//! A process's real-time timer: `setitimer` and `getitimer`, its `SIGALRM` at a call after its
//! time, a waiting thread cut short by it, and its interval. The rig's counter runs at 24 MHz.

mod rig;

use belljar_linux::{Delivery, Memory, Regs, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const SIGALRM: u64 = 14;
const HANDLER: u64 = PROGRAM_BASE + 0x100;
const TICKS_PER_MS: u64 = 24_000;
const VFORK: u64 = 0x100 | 0x4000 | 17;
const CHILD_STACK: u64 = STACK.0 + 0x8000;

/// A `struct itimerval` of an interval and a value, each in microseconds.
fn itimerval(every_us: u64, value_us: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    for (at, us) in [(0, every_us), (16, value_us)] {
        b[at..at + 8].copy_from_slice(&(us / 1_000_000).to_le_bytes());
        b[at + 8..at + 16].copy_from_slice(&(us % 1_000_000).to_le_bytes());
    }
    b
}

/// The interval and the time left of the `struct itimerval` at `at`, in microseconds.
fn read_itimerval(s: &S<'_>, at: u64) -> (u64, u64) {
    let b = s.memory().bytes(at, 32).unwrap();
    let w = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    (w(0) * 1_000_000 + w(8), w(16) * 1_000_000 + w(24))
}

fn catch(s: &mut S<'_>, scratch: u64) {
    let mut act = Vec::new();
    for w in [HANDLER, 0, 0, 0] {
        act.extend(w.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(scratch, 32)
        .unwrap()
        .copy_from_slice(&act);
    assert_eq!(ret(s, nr::RT_SIGACTION, [SIGALRM, scratch, 0, 8, 0, 0]), 0);
}

fn regs() -> Regs {
    Regs {
        sp: STACK.1 - 0x1000,
        pc: PROGRAM_BASE + 0x44,
        ..Default::default()
    }
}

#[test]
fn a_timer_is_set_read_back_and_stopped() {
    let mut rig = Rig::new();
    let new = rig.put(&itimerval(0, 1_500_000));
    let zero = rig.put(&itimerval(0, 0));
    let bad = rig.put(&itimerval(0, 0));
    let old = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    assert_eq!(ret(&mut s, nr::GETITIMER, [0, old, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerval(&s, old), (0, 0), "no timer at first");
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, new, old, 0, 0, 0]), 0);
    assert_eq!(read_itimerval(&s, old), (0, 0), "the old one was stopped");
    assert_eq!(s.alarm_ticks(), 1_500 * TICKS_PER_MS);
    s.at(500 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETITIMER, [0, old, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerval(&s, old), (0, 1_000_000), "a second left");
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, zero, old, 0, 0, 0]), 0);
    assert_eq!(
        read_itimerval(&s, old),
        (0, 1_000_000),
        "the old one is read back"
    );
    assert_eq!(s.alarm_ticks(), u64::MAX, "a time of zero stops it");
    // A microsecond field out of range is EINVAL, and changes nothing.
    s.memory_mut()
        .bytes_mut(bad + 24, 8)
        .unwrap()
        .copy_from_slice(&1_000_000u64.to_le_bytes());
    assert_eq!(
        ret(&mut s, nr::SETITIMER, [0, bad, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::SETITIMER, [0, 1, 0, 0, 0, 0]),
        -errno::EFAULT
    );
    assert_eq!(
        ret(&mut s, nr::SETITIMER, [3, new, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    // A timer of processor time goes to the host, which says the world lacks it.
    assert!(matches!(
        s.syscall(nr::SETITIMER, [1, new, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::SETITIMER,
            ..
        }
    ));
    assert_eq!(s.alarm_ticks(), u64::MAX);
}

#[test]
fn a_timer_signals_its_process_at_the_first_call_after_its_time_and_runs_again_by_its_interval() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let word = AtomicU64::new(0);
    let mut rig = Rig::new();
    let scratch = rig.put(&[0; 32]);
    let new = rig.put(&itimerval(100_000, 100_000));
    let mut s = rig.sentry().with_alarm_word(&word);
    assert_eq!(word.load(Ordering::Acquire), u64::MAX);
    s.on_thread(0);
    s.at(0);
    catch(&mut s, scratch);
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, new, 0, 0, 0, 0]), 0);
    assert_eq!(word.load(Ordering::Acquire), 100 * TICKS_PER_MS);
    s.at(99 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due(), "not yet");
    // Three intervals pass with no call: one signal, as a standard signal does not queue.
    s.at(350 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(s.signal_due());
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(r.pc, HANDLER);
    assert_eq!(r.x[0], SIGALRM);
    let code = i32::from_le_bytes(s.memory().bytes(r.x[1] + 8, 4).unwrap().try_into().unwrap());
    assert_eq!(code, 0x80, "SI_KERNEL");
    assert_eq!(
        word.load(Ordering::Acquire),
        400 * TICKS_PER_MS,
        "the next time"
    );
}

#[test]
fn a_waiting_thread_is_cut_short_by_its_processs_timer() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    let scratch = rig.put(&[0; 32]);
    let new = rig.put(&itimerval(0, 10_000));
    let status = rig.put(&[0; 4]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    s.on_thread(0);
    s.at(0);
    let Step::Start(t) = s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) else {
        panic!("vfork");
    };
    s.on_thread(t.slot);
    exec(&mut s, path, argv, 0).expect("execve");
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]),
        Step::Return(t.tid)
    );
    catch(&mut s, scratch);
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, new, 0, 0, 0, 0]), 0);
    // The parent waits for its child; the child's call after the time cuts the wait short.
    let Step::Block(_) = s.syscall(nr::WAIT4, [u64::MAX, status, 0, 0, 0, 0]) else {
        panic!("a wait blocks");
    };
    s.on_thread(t.slot);
    s.at(20 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), t.tid);
    assert!(
        !s.signal_due(),
        "the child has no timer: fork does not copy it"
    );
    assert_eq!(s.interrupt_due(), Some(0));
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::WAIT4, [u64::MAX, status, 0, 0, 0, 0]),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::WAIT4, 0), Delivery::Handled);
}

#[test]
fn a_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_sigalrm() {
    let mut rig = Rig::new();
    let new = rig.put(&itimerval(0, 1_000));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, new, 0, 0, 0, 0]), 0);
    s.at(TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    let mut r = regs();
    assert_eq!(
        s.deliver(&mut r, nr::GETPID, 0),
        Delivery::Fatal(Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [128 + SIGALRM, 0, 0, 0, 0, 0]
        })
    );
}
