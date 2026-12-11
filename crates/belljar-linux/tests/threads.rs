//! The threads of a world (ADR 0030): `clone` of a thread, its ID, its end, and the waits the
//! sentry hands to the host, decided against a fake program memory.

use std::sync::atomic::AtomicU64;

use belljar_linux::{
    Clock, MAX_THREADS, NewThread, Sentry, SliceMemory, Step, ThreadExit, Wait, Wake, errno, nr,
};
use carboy::{DEFAULT_MISSES, Image, ReadSet};
use carboy_testkit::FakeTree;

const BASE: u64 = 0x4020_0000;
const IMAGE_BASE: u64 = 0x8000_0000;
/// The flags glibc's `pthread_create` passes.
const GLIBC: u64 = 0x3d0f00;
/// The flags musl's `pthread_create` passes, with `CLONE_DETACHED`.
const MUSL: u64 = 0x7d0f00;
const SIGCHLD: u64 = 17;
const FREQ: u64 = 1_000_000_000;

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
    table: Box<belljar_linux::Processes>,
}

impl Rig {
    fn new() -> Rig {
        let mut t = FakeTree::new();
        t.file(b"a", b"a");
        let image = carboy_testkit::image_of(&t, 1);
        let space = Image::open(&image).unwrap().number_space();
        Rig {
            image,
            program: vec![0; 0x1_0000],
            bits: (0..ReadSet::words_for(space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
            table: Box::new(belljar_linux::Processes::NEW),
        }
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(BASE, &mut self.program, IMAGE_BASE, &self.image);
        // A counter of one tick a nanosecond, at 100 s since the start, which was at 1000 s.
        Sentry::new(
            Image::open(&self.image).unwrap(),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_clock(Clock {
            epoch_ns: 1_000 * 1_000_000_000,
            start: 0,
            frequency: FREQ,
        })
    }
}

fn call(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, a: [u64; 6]) -> Step {
    s.at(100 * FREQ);
    s.syscall(nr, a)
}

fn word(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> u32 {
    u32::from_le_bytes(
        belljar_linux::Memory::bytes(s.memory(), at, 4)
            .unwrap()
            .try_into()
            .unwrap(),
    )
}

fn put(s: &mut Sentry<'_, SliceMemory<'_>>, at: u64, bytes: &[u8]) {
    belljar_linux::Memory::bytes_mut(s.memory_mut(), at, bytes.len())
        .unwrap()
        .copy_from_slice(bytes);
}

fn timespec(s: &mut Sentry<'_, SliceMemory<'_>>, at: u64, secs: i64, nsec: i64) {
    put(s, at, &secs.to_le_bytes());
    put(s, at + 8, &nsec.to_le_bytes());
}

#[test]
fn a_thread_clone_asks_the_host_to_start_it_and_writes_its_id() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let (ptid, ctid) = (BASE + 0x100, BASE + 0x104);
    let step = call(
        &mut s,
        nr::CLONE,
        [GLIBC, BASE + 0x8000, ptid, 0x77, ctid, 0],
    );
    assert_eq!(
        step,
        Step::Start(NewThread {
            slot: 1,
            tid: 2,
            stack: BASE + 0x8000,
            tls: Some(0x77),
            vfork: false,
            space: None,
        })
    );
    assert_eq!(word(&s, ptid), 2, "CLONE_PARENT_SETTID");
    assert_eq!(s.threads(), 2);
    s.on_thread(1);
    assert_eq!(call(&mut s, nr::GETTID, [0; 6]), Step::Return(2));
    assert_eq!(
        call(&mut s, nr::GETPID, [0; 6]),
        Step::Return(1),
        "one process"
    );
    s.on_thread(0);
    assert_eq!(call(&mut s, nr::GETTID, [0; 6]), Step::Return(1));
    // musl's flags too, and a thread made by a thread.
    s.on_thread(1);
    let Step::Start(t) = call(&mut s, nr::CLONE, [MUSL, BASE + 0x9000, ptid, 0, ctid, 0]) else {
        panic!("musl's clone is a thread");
    };
    assert_eq!((t.slot, t.tid), (2, 3));
}

#[test]
fn a_clone_that_is_not_a_thread_or_has_a_bad_stack_is_refused() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    // fork is a process (ADR 0038): this rig gives the sentry no record of address spaces for
    // one, so it has no memory for it.
    assert_eq!(
        call(&mut s, nr::CLONE, [SIGCHLD, 0, 0, 0, 0, 0]),
        Step::Return(-errno::ENOMEM)
    );
    assert_eq!(
        call(
            &mut s,
            nr::CLONE,
            [GLIBC | SIGCHLD, BASE + 0x8000, 0, 0, 0, 0]
        ),
        Step::Return(-errno::ENOSYS)
    );
    assert_eq!(
        call(&mut s, nr::CLONE, [GLIBC, 0, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        call(&mut s, nr::CLONE, [GLIBC, BASE + 8, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert!(
        matches!(
            call(&mut s, nr::CLONE, [GLIBC, BASE + 0x8000, 0x10, 0, 0, 0]),
            Step::Start(_)
        ),
        "an unmapped ID word is skipped, as on Linux"
    );
    assert_eq!(
        call(&mut s, nr::CLONE3, [0; 6]),
        Step::Return(-errno::ENOSYS),
        "glibc falls back to clone"
    );
    assert_eq!(s.threads(), 2, "only the thread took a slot");
}

#[test]
fn the_slots_run_out_and_a_failed_start_frees_its_slot() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    for i in 1..MAX_THREADS {
        assert!(
            matches!(call(&mut s, nr::CLONE, [GLIBC, BASE + 0x8000, 0, 0, 0, 0]), Step::Start(t) if t.slot as usize == i)
        );
    }
    assert_eq!(
        call(&mut s, nr::CLONE, [GLIBC, BASE + 0x8000, 0, 0, 0, 0]),
        Step::Return(-errno::EAGAIN)
    );
    s.thread_failed(5);
    assert!(
        matches!(call(&mut s, nr::CLONE, [GLIBC, BASE + 0x8000, 0, 0, 0, 0]), Step::Start(t) if t.slot == 5)
    );
    s.thread_failed(0);
    assert_eq!(
        s.threads(),
        MAX_THREADS,
        "the first thread is never freed so"
    );
}

#[test]
fn a_thread_end_clears_its_id_word_and_the_last_end_ends_the_world() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let ctid = BASE + 0x200;
    call(&mut s, nr::CLONE, [GLIBC, BASE + 0x8000, 0, 0, ctid, 0]);
    put(&mut s, ctid, &2u32.to_le_bytes());
    s.on_thread(1);
    assert_eq!(
        call(&mut s, nr::EXIT, [3, 0, 0, 0, 0, 0]),
        Step::ExitThread(ThreadExit {
            status: 3,
            clear_tid: ctid
        })
    );
    assert_eq!(word(&s, ctid), 0, "the joiner sees zero");
    assert_eq!(
        call(&mut s, nr::GETTID, [0; 6]),
        Step::Return(0),
        "an ended slot is no thread"
    );
    s.on_thread(0);
    assert_eq!(
        call(&mut s, nr::SET_TID_ADDRESS, [BASE + 0x300, 0, 0, 0, 0, 0]),
        Step::Return(1)
    );
    assert_eq!(
        call(&mut s, nr::EXIT, [7, 0, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [7, 0, 0, 0, 0, 0]
        },
        "the last thread's end is the world's"
    );
}

#[test]
fn a_futex_wait_goes_to_the_host_only_while_the_word_holds_its_value() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let f = BASE + 0x400;
    put(&mut s, f, &5u32.to_le_bytes());
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 128, 5, 0, 0, 0]),
        Step::Wait(Wait {
            addr: f,
            value: 5,
            bitset: u32::MAX,
            timeout_ns: None
        })
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 128, 6, 0, 0, 0]),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f + 2, 0, 5, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "unaligned"
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [0x10, 0, 5, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 9, 5, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "a bitset of 0"
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 6, 0, 0, 0, 0]),
        Step::Return(-errno::ENOSYS),
        "PI futexes"
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 1 | 128, i32::MAX as u64, 0, 0, 0]),
        Step::Wake(Wake {
            addr: f,
            count: i32::MAX as u32,
            bitset: u32::MAX
        })
    );
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 10, 1, 0, 0, 4]),
        Step::Wake(Wake {
            addr: f,
            count: 1,
            bitset: 4
        })
    );
}

#[test]
fn a_futex_timeout_is_relative_for_wait_and_absolute_for_wait_bitset() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let (f, ts) = (BASE + 0x400, BASE + 0x500);
    timespec(&mut s, ts, 1, 500);
    let wait = |timeout_ns| {
        Step::Wait(Wait {
            addr: f,
            value: 0,
            bitset: u32::MAX,
            timeout_ns,
        })
    };
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 0, 0, ts, 0, 0]),
        wait(Some(1_000_000_500))
    );
    // Monotonic: the clock reads 100 s, so 101 s is one second away.
    timespec(&mut s, ts, 101, 0);
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 9, 0, ts, 0, u32::MAX as u64]),
        wait(Some(1_000_000_000))
    );
    // Realtime: the wall clock reads 1100 s.
    timespec(&mut s, ts, 1_102, 0);
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 9 | 256, 0, ts, 0, u32::MAX as u64]),
        wait(Some(2_000_000_000))
    );
    timespec(&mut s, ts, 50, 0);
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 9, 0, ts, 0, u32::MAX as u64]),
        Step::Return(-errno::ETIMEDOUT),
        "passed"
    );
    timespec(&mut s, ts, 1, 1_000_000_000);
    assert_eq!(
        call(&mut s, nr::FUTEX, [f, 0, 0, ts, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
}

#[test]
fn a_sleep_goes_to_the_host_for_the_time_left() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let ts = BASE + 0x500;
    timespec(&mut s, ts, 0, 2_000);
    assert_eq!(
        call(&mut s, nr::NANOSLEEP, [ts, 0, 0, 0, 0, 0]),
        Step::Sleep(2_000)
    );
    timespec(&mut s, ts, 103, 0);
    assert_eq!(
        call(&mut s, nr::CLOCK_NANOSLEEP, [1, 1, ts, 0, 0, 0]),
        Step::Sleep(3_000_000_000),
        "absolute"
    );
    timespec(&mut s, ts, 0, 0);
    assert_eq!(
        call(&mut s, nr::NANOSLEEP, [ts, 0, 0, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(
        call(&mut s, nr::CLOCK_NANOSLEEP, [99, 0, ts, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "no such clock"
    );
    assert_eq!(
        call(&mut s, nr::CLOCK_NANOSLEEP, [1, 2, ts, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(call(&mut s, nr::SCHED_YIELD, [0; 6]), Step::Return(0));
    assert_eq!(
        call(&mut s, nr::SCHED_GETSCHEDULER, [0; 6]),
        Step::Return(0)
    );
    put(&mut s, BASE + 0x700, &7u32.to_le_bytes());
    assert_eq!(
        call(&mut s, nr::SCHED_GETPARAM, [0, BASE + 0x700, 0, 0, 0, 0]),
        Step::Return(0)
    );
    assert_eq!(word(&s, BASE + 0x700), 0);
    assert_eq!(
        call(&mut s, nr::SCHED_GETPARAM, [0, 8, 0, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
    assert_eq!(
        call(&mut s, nr::SCHED_SETAFFINITY, [0, 8, BASE, 0, 0, 0]),
        Step::Return(0)
    );
}

#[test]
fn the_program_is_told_the_hosts_cpus() {
    let mut r = Rig::new();
    let mask = BASE + 0x600;
    let mut s = r.sentry().with_cpus(12);
    assert_eq!(
        call(&mut s, nr::SCHED_GETAFFINITY, [0, 8, mask, 0, 0, 0]),
        Step::Return(8)
    );
    assert_eq!(word(&s, mask), 0xfff);
    let mut s = r.sentry().with_cpus(200);
    call(&mut s, nr::SCHED_GETAFFINITY, [0, 8, mask, 0, 0, 0]);
    assert_eq!(word(&s, mask), u32::MAX, "at most 64");
}

#[test]
fn ppoll_finds_every_descriptor_ready_and_waits_only_when_asked_for_nothing() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    let path = BASE + 0x800;
    put(&mut s, path, b"a\0");
    let Step::Return(fd) = call(&mut s, nr::OPENAT, [(-100i64) as u64, path, 0, 0, 0, 0]) else {
        panic!("open");
    };
    let fds = BASE + 0x900;
    let entries: [(i32, u16); 5] = [(0, 1), (1, 4), (fd as i32, 1), (99, 1), (-1, 1)];
    for (i, (f, ev)) in entries.iter().enumerate() {
        let at = fds + i as u64 * 8;
        put(&mut s, at, &f.to_le_bytes());
        put(&mut s, at + 4, &ev.to_le_bytes());
        put(&mut s, at + 6, &0xffffu16.to_le_bytes());
    }
    assert_eq!(
        call(&mut s, nr::PPOLL, [fds, 5, 0, 0, 8, 0]),
        Step::Return(4)
    );
    let revents: Vec<u32> = (0..5).map(|i| word(&s, fds + i * 8 + 4) >> 16).collect();
    assert_eq!(
        revents,
        [0x10, 0x4, 0x1, 0x20, 0],
        "hang-up, out, in, invalid, ignored"
    );
    let ts = BASE + 0xa00;
    timespec(&mut s, ts, 0, 5_000);
    // With nothing to poll, the thread waits on the poll word (ADR 0040), for the time given.
    let Step::Block(wait) = call(&mut s, nr::PPOLL, [0, 0, ts, 0, 8, 0]) else {
        panic!("a poll of nothing waits");
    };
    assert_eq!(wait.timeout_ns, Some(5_000));
    // A call with no limit waits until the world ends or a change wakes it: no time.
    let mut again = Rig::new();
    let mut s = again.sentry();
    let Step::Block(wait) = call(&mut s, nr::PPOLL, [0, 0, 0, 0, 8, 0]) else {
        panic!("a poll of nothing waits");
    };
    assert_eq!(wait.timeout_ns, None, "until the end");
    assert_eq!(
        call(&mut s, nr::PPOLL, [0x10, 1, 0, 0, 8, 0]),
        Step::Return(-errno::EFAULT)
    );
}
