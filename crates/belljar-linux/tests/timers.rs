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
    handle(s, scratch, SIGALRM, 0);
}

/// Catches `sig` with `SA_NODEFER`, so a handler that has not returned does not block the next.
fn catch_signal(s: &mut S<'_>, scratch: u64, sig: u64) {
    handle(s, scratch, sig, 0x4000_0000);
}

fn handle(s: &mut S<'_>, scratch: u64, sig: u64, flags: u64) {
    let mut act = Vec::new();
    for w in [HANDLER, flags, 0, 0] {
        act.extend(w.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(scratch, 32)
        .unwrap()
        .copy_from_slice(&act);
    assert_eq!(ret(s, nr::RT_SIGACTION, [sig, scratch, 0, 8, 0, 0]), 0);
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

#[test]
fn the_time_left_is_cut_to_a_microsecond_as_linux_cuts_it() {
    // Regression: rounded up, a second's timer read a tick after it was set read a whole second,
    // as if no time had passed.
    let mut rig = Rig::new();
    let new = rig.put(&itimerval(0, 1_000_000));
    let old = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    assert_eq!(ret(&mut s, nr::SETITIMER, [0, new, 0, 0, 0, 0]), 0);
    s.at(1);
    assert_eq!(ret(&mut s, nr::GETITIMER, [0, old, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerval(&s, old), (0, 999_999));
    // A timer that runs never reads as stopped.
    s.at(1_000 * TICKS_PER_MS - 1);
    assert_eq!(ret(&mut s, nr::GETITIMER, [0, old, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerval(&s, old), (0, 1));
}

const CLOCK_REALTIME: u64 = 0;
const CLOCK_MONOTONIC: u64 = 1;
const CLOCK_BOOTTIME: u64 = 7;
const CLOCK_TAI: u64 = 11;
const TIMER_ABSTIME: u64 = 1;
const SIGEV_SIGNAL: i32 = 0;
const SIGEV_NONE: i32 = 1;
const SIGEV_THREAD: i32 = 2;
const SIGEV_THREAD_ID: i32 = 4;
const SIGUSR1: u64 = 10;
const SI_TIMER: i32 = -2;
const EPOCH_NS: u64 = 1_700_000_000_000_000_000;
const NS_PER_MS: u64 = 1_000_000;

/// A `struct itimerspec` of an interval and a value, each in nanoseconds.
fn itimerspec(every_ns: u64, value_ns: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    for (at, ns) in [(0, every_ns), (16, value_ns)] {
        b[at..at + 8].copy_from_slice(&(ns / 1_000_000_000).to_le_bytes());
        b[at + 8..at + 16].copy_from_slice(&(ns % 1_000_000_000).to_le_bytes());
    }
    b
}

/// The interval and the time left of the `struct itimerspec` at `at`, in nanoseconds.
fn read_itimerspec(s: &S<'_>, at: u64) -> (u64, u64) {
    let b = s.memory().bytes(at, 32).unwrap();
    let w = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    (w(0) * 1_000_000_000 + w(8), w(16) * 1_000_000_000 + w(24))
}

/// A `struct sigevent`.
fn sigevent(value: u64, signo: i32, notify: i32, tid: i32) -> [u8; 64] {
    let mut b = [0u8; 64];
    b[..8].copy_from_slice(&value.to_le_bytes());
    b[8..12].copy_from_slice(&signo.to_le_bytes());
    b[12..16].copy_from_slice(&notify.to_le_bytes());
    b[16..20].copy_from_slice(&tid.to_le_bytes());
    b
}

fn int_at(s: &S<'_>, at: u64) -> i32 {
    i32::from_le_bytes(s.memory().bytes(at, 4).unwrap().try_into().unwrap())
}

/// The ID `timer_create` wrote at `out`, after it answered 0.
fn create(s: &mut S<'_>, clock: u64, sevp: u64, out: u64) -> u64 {
    assert_eq!(ret(s, nr::TIMER_CREATE, [clock, sevp, out, 0, 0, 0]), 0);
    int_at(s, out) as u64
}

/// The signal number, code, `si_tid`, `si_overrun` and `sigval` of the frame `deliver` made.
fn timer_info(s: &S<'_>, r: &Regs) -> (u64, i32, i32, i32, u64) {
    let b = s.memory().bytes(r.x[1], 32).unwrap();
    let int = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let value = u64::from_le_bytes(b[24..32].try_into().unwrap());
    (r.x[0], int(8), int(16), int(20), value)
}

#[test]
fn a_posix_timer_signals_sigalrm_with_si_timer_and_its_id_as_coreutils_timeout_sets_it() {
    // Regression: `timer_create` went to the host, which ended the whole world for a call it
    // lacked, so `timeout 1 sleep 5` could not run.
    let mut rig = Rig::new();
    let scratch = rig.put(&[0; 32]);
    let id_at = rig.put(&[0xff; 4]);
    let new = rig.put(&itimerspec(0, 1_000 * NS_PER_MS));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    catch(&mut s, scratch);
    // As coreutils' `timeout`: the real-time clock, no `sigevent`, a relative time.
    let id = create(&mut s, CLOCK_REALTIME, 0, id_at);
    assert_eq!(id, 0, "the first ID");
    assert_eq!(s.alarm_ticks(), u64::MAX, "a new timer is not set");
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, new, 0, 0, 0]), 0);
    assert_eq!(s.alarm_ticks(), 1_000 * TICKS_PER_MS);
    s.at(999 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due(), "not yet");
    s.at(1_000 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(s.signal_due());
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(timer_info(&s, &r), (SIGALRM, SI_TIMER, 0, 0, 0));
    assert_eq!(
        s.alarm_ticks(),
        u64::MAX,
        "a timer with no interval fires once"
    );
    assert_eq!(ret(&mut s, nr::TIMER_GETTIME, [id, scratch, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerspec(&s, scratch), (0, 0));
    // The next timer has the next ID, which its signal carries as its `sigval`.
    assert_eq!(create(&mut s, CLOCK_MONOTONIC, 0, id_at), 1);
}

#[test]
fn a_posix_timer_is_read_back_set_on_each_clock_by_an_absolute_time_stopped_and_deleted() {
    let mut rig = Rig::new();
    let id_at = rig.put(&[0; 4]);
    let periodic = rig.put(&itimerspec(100 * NS_PER_MS, 1_500 * NS_PER_MS));
    let wall = rig.put(&itimerspec(0, EPOCH_NS + 2_000 * NS_PER_MS));
    let mono = rig.put(&itimerspec(0, 3_000 * NS_PER_MS));
    let passed = rig.put(&itimerspec(0, EPOCH_NS - NS_PER_MS));
    let zero = rig.put(&itimerspec(100 * NS_PER_MS, 0));
    let old = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    let id = create(&mut s, CLOCK_REALTIME, 0, id_at);
    assert_eq!(
        ret(&mut s, nr::TIMER_SETTIME, [id, 0, periodic, old, 0, 0]),
        0
    );
    assert_eq!(read_itimerspec(&s, old), (0, 0), "it was not set");
    s.at(500 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::TIMER_GETTIME, [id, old, 0, 0, 0, 0]), 0);
    assert_eq!(
        read_itimerspec(&s, old),
        (100 * NS_PER_MS, 1_000 * NS_PER_MS)
    );
    // An absolute time on the real-time clock is the wall clock's.
    assert_eq!(
        ret(
            &mut s,
            nr::TIMER_SETTIME,
            [id, TIMER_ABSTIME, wall, old, 0, 0]
        ),
        0
    );
    assert_eq!(
        read_itimerspec(&s, old),
        (100 * NS_PER_MS, 1_000 * NS_PER_MS),
        "the old value is the timer as it was"
    );
    assert_eq!(s.alarm_ticks(), 2_000 * TICKS_PER_MS);
    // On the monotonic, boot-time and TAI clocks too.
    for (clock, at) in [
        (CLOCK_MONOTONIC, mono),
        (CLOCK_BOOTTIME, mono),
        (CLOCK_TAI, wall),
    ] {
        let other = create(&mut s, clock, 0, id_at);
        assert_eq!(
            ret(
                &mut s,
                nr::TIMER_SETTIME,
                [other, TIMER_ABSTIME, at, 0, 0, 0]
            ),
            0
        );
        let want = if clock == CLOCK_TAI { 2_000 } else { 3_000 };
        assert_eq!(ret(&mut s, nr::TIMER_GETTIME, [other, old, 0, 0, 0, 0]), 0);
        assert_eq!(read_itimerspec(&s, old), (0, (want - 500) * NS_PER_MS));
        assert_eq!(ret(&mut s, nr::TIMER_DELETE, [other, 0, 0, 0, 0, 0]), 0);
    }
    // An absolute time that has passed fires at the next call.
    assert_eq!(
        ret(
            &mut s,
            nr::TIMER_SETTIME,
            [id, TIMER_ABSTIME, passed, 0, 0, 0]
        ),
        0
    );
    assert_eq!(s.alarm_ticks(), 500 * TICKS_PER_MS);
    // A time of zero stops it, its interval with it.
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, zero, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::TIMER_GETTIME, [id, old, 0, 0, 0, 0]), 0);
    assert_eq!(read_itimerspec(&s, old), (0, 0));
    assert_eq!(s.alarm_ticks(), u64::MAX);
    // Deleted, it is gone, and its ID is free for the next.
    assert_eq!(
        ret(&mut s, nr::TIMER_SETTIME, [id, 0, periodic, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::TIMER_DELETE, [id, 0, 0, 0, 0, 0]), 0);
    assert_eq!(s.alarm_ticks(), u64::MAX, "a deleted timer fires no more");
    for call in [nr::TIMER_DELETE, nr::TIMER_GETOVERRUN] {
        assert_eq!(ret(&mut s, call, [id, 0, 0, 0, 0, 0]), -errno::EINVAL);
    }
    assert_eq!(
        ret(&mut s, nr::TIMER_GETTIME, [id, old, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(create(&mut s, CLOCK_REALTIME, 0, id_at), id);
}

#[test]
fn a_sigevent_names_the_signal_its_value_a_thread_or_no_signal() {
    let mut rig = Rig::new();
    let scratch = rig.put(&[0; 32]);
    let id_at = rig.put(&[0; 4]);
    let usr1 = rig.put(&sigevent(
        0x1234_5678_9abc_def0,
        SIGUSR1 as i32,
        SIGEV_SIGNAL,
        0,
    ));
    let quiet = rig.put(&sigevent(7, 0, SIGEV_NONE, 0));
    let by_thread = rig.put(&sigevent(9, SIGUSR1 as i32, SIGEV_THREAD, 0));
    let to_thread = rig.put(&[0; 64]);
    let soon = rig.put(&itimerspec(0, 10 * NS_PER_MS));
    let every = rig.put(&itimerspec(100 * NS_PER_MS, 100 * NS_PER_MS));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    catch_signal(&mut s, scratch, SIGUSR1);
    // A signal and a `sigval` of its own.
    let id = create(&mut s, CLOCK_MONOTONIC, usr1, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, soon, 0, 0, 0]), 0);
    s.at(10 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(
        timer_info(&s, &r),
        (SIGUSR1, SI_TIMER, id as i32, 0, 0x1234_5678_9abc_def0)
    );
    // `SIGEV_THREAD` is a signal to the process for the kernel: the C library makes the thread.
    let id = create(&mut s, CLOCK_MONOTONIC, by_thread, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, soon, 0, 0, 0]), 0);
    s.at(20 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(timer_info(&s, &r), (SIGUSR1, SI_TIMER, id as i32, 0, 9));
    // No signal: the world plans no wake for it, and `timer_gettime` moves it on by its interval.
    let id = create(&mut s, CLOCK_MONOTONIC, quiet, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, every, 0, 0, 0]), 0);
    assert_eq!(s.alarm_ticks(), u64::MAX);
    s.at(370 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due());
    assert_eq!(ret(&mut s, nr::TIMER_GETTIME, [id, scratch, 0, 0, 0, 0]), 0);
    assert_eq!(
        read_itimerspec(&s, scratch),
        (100 * NS_PER_MS, 50 * NS_PER_MS),
        "due at 420 ms, after 120, 220 and 320"
    );
    // A thread of the process: its signal goes to that thread alone.
    let flags = belljar_linux::thread::THREAD_FLAGS;
    let Step::Start(t) = s.syscall(nr::CLONE, [flags, STACK.0 + 0x4000, 0, 0, 0, 0]) else {
        panic!("a thread");
    };
    s.memory_mut()
        .bytes_mut(to_thread, 64)
        .unwrap()
        .copy_from_slice(&sigevent(3, SIGUSR1 as i32, SIGEV_THREAD_ID, t.tid as i32));
    let id = create(&mut s, CLOCK_MONOTONIC, to_thread, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, soon, 0, 0, 0]), 0);
    s.at(400 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due(), "not for the thread that called");
    s.on_thread(t.slot);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(s.signal_due(), "for the thread it names");
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(timer_info(&s, &r), (SIGUSR1, SI_TIMER, id as i32, 0, 3));
}

#[test]
fn a_sigevent_timer_or_clock_that_linux_refuses_is_refused_as_linux_refuses_it() {
    let mut rig = Rig::new();
    let id_at = rig.put(&[0; 4]);
    let no_signal = rig.put(&sigevent(0, 0, SIGEV_SIGNAL, 0));
    let past_rtmax = rig.put(&sigevent(0, 65, SIGEV_SIGNAL, 0));
    let no_notify = rig.put(&sigevent(0, SIGUSR1 as i32, 7, 0));
    let no_thread = rig.put(&sigevent(0, SIGUSR1 as i32, SIGEV_THREAD_ID, 999));
    let new = rig.put(&itimerspec(0, NS_PER_MS));
    let bad_ns = rig.put(&itimerspec(0, NS_PER_MS));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    let create_err = |s: &mut S<'_>, clock: u64, sevp: u64, out: u64| {
        ret(s, nr::TIMER_CREATE, [clock, sevp, out, 0, 0, 0])
    };
    // Clocks Linux sets no timer on, the alarm clocks (no real-time clock device), and a clock
    // device's descriptor.
    let fd_clock = (((!3i64) << 3) | 3) as u64;
    for clock in [4, 5, 6, 8, 9, fd_clock] {
        assert_eq!(
            create_err(&mut s, clock, 0, id_at),
            -errno::ENOTSUP,
            "{clock}"
        );
    }
    for clock in [10, 12, 1 << 20] {
        assert_eq!(
            create_err(&mut s, clock, 0, id_at),
            -errno::EINVAL,
            "{clock}"
        );
    }
    // A clock of processor time goes to the host, which says the world lacks it.
    let cpu_of_pid = (((!1i64) << 3) | 2) as u64;
    for clock in [2, 3, cpu_of_pid] {
        assert!(matches!(
            s.syscall(nr::TIMER_CREATE, [clock, 0, id_at, 0, 0, 0]),
            Step::Forward {
                nr: nr::TIMER_CREATE,
                ..
            }
        ));
    }
    for sevp in [no_signal, past_rtmax, no_notify, no_thread] {
        assert_eq!(
            create_err(&mut s, CLOCK_REALTIME, sevp, id_at),
            -errno::EINVAL
        );
    }
    assert_eq!(create_err(&mut s, CLOCK_REALTIME, 1, id_at), -errno::EFAULT);
    assert_eq!(create_err(&mut s, CLOCK_REALTIME, 0, 1), -errno::EFAULT);
    // A refused call takes no ID.
    let id = create(&mut s, CLOCK_REALTIME, 0, id_at);
    assert_eq!(id, 0);
    // `timer_settime`: no new value, a field out of range or a timer that is not.
    s.memory_mut()
        .bytes_mut(bad_ns + 24, 8)
        .unwrap()
        .copy_from_slice(&1_000_000_000u64.to_le_bytes());
    let settime = |s: &mut S<'_>, id: u64, new: u64, old: u64| {
        ret(s, nr::TIMER_SETTIME, [id, 0, new, old, 0, 0])
    };
    assert_eq!(settime(&mut s, id, 0, 0), -errno::EINVAL);
    assert_eq!(settime(&mut s, id, bad_ns, 0), -errno::EINVAL);
    assert_eq!(settime(&mut s, id, 1, 0), -errno::EFAULT);
    // An ID is an `int`: the high half of the register is not read.
    assert_eq!(settime(&mut s, (1 << 32) | id, new, 0), 0);
    for other in [1, 99, u64::MAX] {
        assert_eq!(settime(&mut s, other, new, 0), -errno::EINVAL, "{other}");
    }
    // An old value it cannot write is EFAULT, and the timer is set all the same, as on Linux.
    assert_eq!(settime(&mut s, id, new, 1), -errno::EFAULT);
    assert_eq!(s.alarm_ticks(), TICKS_PER_MS);
    assert_eq!(
        ret(&mut s, nr::TIMER_GETTIME, [id, 1, 0, 0, 0, 0]),
        -errno::EFAULT
    );
    // Every ID taken is EAGAIN.
    for _ in 1..16 {
        create(&mut s, CLOCK_MONOTONIC, 0, id_at);
    }
    assert_eq!(
        create_err(&mut s, CLOCK_MONOTONIC, 0, id_at),
        -errno::EAGAIN
    );
}

#[test]
fn expiries_while_a_timers_signal_is_pending_are_its_overrun() {
    let mut rig = Rig::new();
    let scratch = rig.put(&[0; 32]);
    let id_at = rig.put(&[0; 4]);
    let every = rig.put(&itimerspec(100 * NS_PER_MS, 100 * NS_PER_MS));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    catch_signal(&mut s, scratch, SIGALRM);
    let id = create(&mut s, CLOCK_MONOTONIC, 0, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, every, 0, 0, 0]), 0);
    // Three expiries with no call: one signal, its overrun two.
    s.at(350 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(s.signal_due());
    assert_eq!(ret(&mut s, nr::TIMER_GETOVERRUN, [id, 0, 0, 0, 0, 0]), 2);
    // Two more while it is still pending add to it, and send nothing more.
    s.at(550 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::TIMER_GETOVERRUN, [id, 0, 0, 0, 0, 0]), 4);
    let mut r = regs();
    assert_eq!(s.deliver(&mut r, nr::GETPID, 0), Delivery::Handled);
    assert_eq!(timer_info(&s, &r), (SIGALRM, SI_TIMER, 0, 4, 0));
    assert!(!s.signal_due(), "one signal");
    // Delivered, the next expiry is a signal of its own.
    s.at(600 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(s.signal_due());
    assert_eq!(ret(&mut s, nr::TIMER_GETOVERRUN, [id, 0, 0, 0, 0, 0]), 0);
    // Set again, the overrun is zero.
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, every, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::TIMER_GETOVERRUN, [id, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn fork_does_not_copy_posix_timers_and_execve_deletes_them() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    let id_at = rig.put(&[0; 4]);
    let new = rig.put(&itimerspec(0, 10 * NS_PER_MS));
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    s.on_thread(0);
    s.at(0);
    let id = create(&mut s, CLOCK_MONOTONIC, 0, id_at);
    let Step::Start(t) = s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) else {
        panic!("vfork");
    };
    s.on_thread(t.slot);
    assert_eq!(
        ret(&mut s, nr::TIMER_SETTIME, [id, 0, new, 0, 0, 0]),
        -errno::EINVAL,
        "the child has no timer"
    );
    let child = create(&mut s, CLOCK_MONOTONIC, 0, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [child, 0, new, 0, 0, 0]), 0);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(
        ret(&mut s, nr::TIMER_GETOVERRUN, [child, 0, 0, 0, 0, 0]),
        -errno::EINVAL,
        "execve deleted it"
    );
    s.at(20 * TICKS_PER_MS);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), t.tid);
    assert!(!s.signal_due(), "a deleted timer fires no more");
}

#[test]
fn a_posix_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_its_signal() {
    let mut rig = Rig::new();
    let id_at = rig.put(&[0; 4]);
    let new = rig.put(&itimerspec(0, NS_PER_MS));
    let mut s = rig.sentry();
    s.on_thread(0);
    s.at(0);
    let id = create(&mut s, CLOCK_REALTIME, 0, id_at);
    assert_eq!(ret(&mut s, nr::TIMER_SETTIME, [id, 0, new, 0, 0, 0]), 0);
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
