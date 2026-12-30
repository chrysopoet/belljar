//! Properties of the sentry's answers over generated input: random calls with random arguments,
//! random paths, and random buffer sizes never panic, every answer is a valid result, and a
//! listing of a folder gives each entry once whatever the buffer size. Deterministic (seeded), so
//! a failure repeats; this is a property test, not coverage-guided fuzzing.

use std::sync::atomic::AtomicU64;

use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::{Memory, PIPE_SIZE, PIPES, Sentry, SliceMemory, Step, nr};
use belljar_testkit::image::{Cases, FakeTree};

const PROGRAM_BASE: u64 = 0x4020_0000;
const IMAGE_BASE: u64 = 0x8000_0000;

fn tree(cases: &mut Cases) -> FakeTree {
    let mut t = FakeTree::new();
    for _ in 0..6 {
        let folder = cases.name();
        t.folder(&folder);
        for _ in 0..(cases.below(20) + 1) {
            let mut path = folder.clone();
            path.push(b'/');
            path.extend(cases.name());
            t.file(&path, &cases.content());
        }
    }
    t.file(b"top.txt", b"top");
    t
}

#[test]
fn random_calls_are_answered_without_a_panic_and_with_valid_results() {
    for seed in 0..40u64 {
        let mut cases = Cases::new(seed);
        let image = belljar_testkit::image::image_of(&tree(&mut cases), 1);
        let number_space = Image::open(&image).expect("image").number_space();
        let bits: Vec<AtomicU64> = (0..ReadSet::words_for(number_space).max(1))
            .map(|_| AtomicU64::new(0))
            .collect();
        let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
        let mut table = Box::new(belljar_linux::Processes::NEW);
        let mut program = vec![0u8; 1 << 16];
        // Random bytes in the program's memory: paths, names and nonsense pointers alike.
        for b in program.iter_mut() {
            *b = cases.below(256) as u8;
        }
        // The files of `/proc` the sentry makes, for an `openat` to name now and then.
        program[..11].copy_from_slice(b"/proc/stat\0");
        program[16..30].copy_from_slice(b"/proc/cpuinfo\0");
        let mut pipes = vec![0u8; PIPES * PIPE_SIZE];
        let mut watches = vec![0u8; belljar_linux::inotify::INOTIFY_AREA];
        let mut s = Sentry::new(
            Image::open(&image).expect("image"),
            SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image)
                .with_pipes(&mut pipes)
                .with_watch_area(&mut watches),
            ReadSet::new(&bits, &misses),
            &mut table,
        );
        let calls = [
            nr::OPENAT,
            nr::CLOSE,
            // Descriptions, duplicates and pipes.
            nr::DUP,
            nr::DUP3,
            nr::PIPE2,
            nr::SOCKETPAIR,
            nr::SENDTO,
            nr::RECVFROM,
            nr::GETSOCKNAME,
            nr::LINKAT,
            nr::FCHOWN,
            nr::FCHOWNAT,
            nr::GETRUSAGE,
            nr::READLINKAT,
            nr::PPOLL,
            // Its sets, its time and its mask's pair random too.
            nr::PSELECT6,
            // Event counters, epoll sets, socket options and shutdown.
            nr::EVENTFD2,
            nr::EPOLL_CREATE1,
            nr::EPOLL_CTL,
            nr::EPOLL_PWAIT,
            nr::EPOLL_PWAIT2,
            nr::CAPGET,
            nr::GETSOCKOPT,
            nr::SHUTDOWN,
            // Process groups and sessions.
            nr::SETSID,
            nr::SETPGID,
            nr::GETPGID,
            nr::GETSID,
            nr::KILL,
            nr::READ,
            nr::LSEEK,
            nr::GETDENTS64,
            nr::FSTAT,
            nr::NEWFSTATAT,
            nr::WRITE,
            // File mappings take a descriptor and an offset from the program.
            nr::MMAP,
            nr::MUNMAP,
            nr::MREMAP,
            nr::MPROTECT,
            nr::MADVISE,
            // The calls of a dynamically linked program's start-up.
            nr::FACCESSAT,
            nr::STATX,
            nr::STATFS,
            nr::FCNTL,
            nr::PRLIMIT64,
            nr::UNAME,
            nr::CLOCK_GETTIME,
            nr::GETCWD,
            nr::RT_SIGACTION,
            nr::GETXATTR,
            nr::LLISTXATTR,
            nr::PRCTL,
            // Processes: a vfork, a fork, a wait, an exit of a child, from random threads.
            nr::CLONE,
            nr::WAIT4,
            nr::WAITID,
            nr::GETPPID,
            // Locks between processes, their `struct flock` random bytes.
            nr::FLOCK,
            // Watches of entries: `wd`s and masks random too.
            nr::INOTIFY_INIT1,
            nr::INOTIFY_ADD_WATCH,
            nr::INOTIFY_RM_WATCH,
            999,
        ];
        for _ in 0..2_000 {
            let call = calls[cases.below(calls.len() as u64) as usize];
            s.on_thread(cases.below(4) as u32);
            let mut args = [0u64; 6];
            for a in args.iter_mut() {
                *a = match cases.below(4) {
                    0 => PROGRAM_BASE + cases.below(1 << 16),
                    1 => cases.below(80),
                    2 => (-100i64) as u64,
                    _ => cases.number(),
                };
            }
            if call == nr::OPENAT && cases.below(4) == 0 {
                args[1] = PROGRAM_BASE + 16 * cases.below(2);
            }
            if call == nr::FCNTL && cases.below(2) == 0 {
                const LOCK_COMMANDS: [u64; 6] = [5, 6, 7, 36, 37, 38];
                args[1] = LOCK_COMMANDS[cases.below(6) as usize];
            }
            if call == nr::CLONE {
                match cases.below(3) {
                    0 => {
                        args[0] = 0x4111;
                        args[1] &= !15;
                    }
                    // A fork, as glibc makes it, with a random ID word.
                    1 => {
                        args[0] = 0x100_0000 | 0x20_0000 | 17;
                        args[1] = 0;
                    }
                    _ => {}
                }
            }
            match s.syscall(call, args) {
                Step::Return(v) => {
                    assert!(
                        v >= 0 || (-v) <= 133,
                        "seed {seed}: a call returned {v}, not a result or an errno"
                    );
                }
                Step::Forward { nr: forwarded, .. } => {
                    assert!(
                        matches!(forwarded, nr::WRITE | nr::EXIT_GROUP | nr::GETRANDOM | 999),
                        "seed {seed}: forwarded {forwarded}"
                    );
                }
                Step::Spill { .. } => panic!("seed {seed}: a sealed world asked for a spill"),
                // A thread call the host carries out, or a pipe's wait.
                Step::Start(_)
                | Step::Block(_)
                | Step::Wait(_)
                | Step::Wake(_)
                | Step::Sleep(_)
                | Step::ExitThread(_)
                | Step::ExitProcess(_)
                | Step::Stop(_) => {}
                // A random path that names a program replaces the one running.
                Step::Exec(_) => {}
                Step::ExecFailed => panic!("seed {seed}: an execve failed past its checks"),
                Step::BlockLinks { .. } => {
                    panic!("seed {seed}: a world with no port waited on a link")
                }
            }
        }
    }
}

#[test]
fn a_listing_gives_each_entry_once_whatever_the_buffer_size() {
    let mut t = FakeTree::new();
    for i in 0..150 {
        t.file(
            format!("entry-{i:03}-{}", "n".repeat(i % 37)).as_bytes(),
            b"x",
        );
    }
    let image = belljar_testkit::image::image_of(&t, 1);
    // The longest record is 72 bytes; a smaller buffer is refused, never read as the end.
    for cap in [72usize, 97, 256, 4096] {
        let number_space = Image::open(&image).expect("image").number_space();
        let bits: Vec<AtomicU64> = (0..ReadSet::words_for(number_space).max(1))
            .map(|_| AtomicU64::new(0))
            .collect();
        let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
        let mut table = Box::new(belljar_linux::Processes::NEW);
        let root = PROGRAM_BASE + 0x100;
        let buf = PROGRAM_BASE + 0x1000;
        let mut program = vec![0u8; 1 << 16];
        program[0x100..0x102].copy_from_slice(b"/\0");
        let mut s = Sentry::new(
            Image::open(&image).expect("image"),
            SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image),
            ReadSet::new(&bits, &misses),
            &mut table,
        );
        let fd = match s.syscall(nr::OPENAT, [(-100i64) as u64, root, 0o200000, 0, 0, 0]) {
            Step::Return(v) => v as u64,
            _ => unreachable!(),
        };
        let mut names = Vec::new();
        loop {
            let n = match s.syscall(nr::GETDENTS64, [fd, buf, cap as u64, 0, 0, 0]) {
                Step::Return(v) => v,
                _ => unreachable!(),
            };
            assert!(n >= 0, "cap {cap}: getdents failed with {n}");
            if n == 0 {
                break;
            }
            let bytes = s.memory().bytes(buf, n as usize).expect("mapped").to_vec();
            let mut i = 0;
            while i < bytes.len() {
                let reclen = u16::from_le_bytes([bytes[i + 16], bytes[i + 17]]) as usize;
                let end = bytes[i + 19..i + reclen]
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap();
                names.push(bytes[i + 19..i + 19 + end].to_vec());
                i += reclen;
            }
        }
        assert_eq!(
            names.len(),
            152,
            "cap {cap}: ., .. and 150 entries, each once"
        );
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 152, "cap {cap}: no entry repeats");
    }
}

#[test]
fn a_buffer_too_small_for_the_next_record_is_einval_not_the_end() {
    let mut t = FakeTree::new();
    t.file(b"a-name-that-is-long-enough-to-need-a-large-buffer", b"x");
    let image = belljar_testkit::image::image_of(&t, 1);
    let bits: Vec<AtomicU64> =
        (0..ReadSet::words_for(Image::open(&image).expect("image").number_space()).max(1))
            .map(|_| AtomicU64::new(0))
            .collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let mut table = Box::new(belljar_linux::Processes::NEW);
    let mut program = vec![0u8; 1 << 16];
    program[0x100..0x102].copy_from_slice(b"/\0");
    let mut s = Sentry::new(
        Image::open(&image).expect("image"),
        SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image),
        ReadSet::new(&bits, &misses),
        &mut table,
    );
    let call =
        |s: &mut Sentry<'_, SliceMemory<'_>>, n: u64, args: [u64; 6]| match s.syscall(n, args) {
            Step::Return(v) => v,
            other => panic!("not answered: {other:?}"),
        };
    let fd = call(
        &mut s,
        nr::OPENAT,
        [(-100i64) as u64, PROGRAM_BASE + 0x100, 0o200000, 0, 0, 0],
    ) as u64;
    let buf = PROGRAM_BASE + 0x1000;
    // "." and ".." fit in 24 bytes each; the child needs 72, so 24 is refused, never read as the end.
    assert_eq!(call(&mut s, nr::GETDENTS64, [fd, buf, 24, 0, 0, 0]), 24);
    assert_eq!(call(&mut s, nr::GETDENTS64, [fd, buf, 24, 0, 0, 0]), 24);
    assert_eq!(call(&mut s, nr::GETDENTS64, [fd, buf, 24, 0, 0, 0]), -22);
    assert!(
        call(&mut s, nr::GETDENTS64, [fd, buf, 4096, 0, 0, 0]) > 0,
        "the child is still there"
    );
    assert_eq!(
        call(&mut s, nr::GETDENTS64, [fd, buf, 4096, 0, 0, 0]),
        0,
        "then the folder ends"
    );
}

/// The memory calls over random arguments: no panic, every address they give lies in
/// the arena and is page aligned, and every other answer is an errno the calls can give.
#[test]
fn random_memory_calls_give_arena_addresses_or_errnos_and_never_panic() {
    const ARENA: u64 = 4 << 20;
    const ERRNOS: [i64; 7] = [12, 19, 22, 38, 14, 1, 9];
    for seed in 0..40u64 {
        let mut cases = Cases::new(seed);
        let mut t = FakeTree::new();
        t.file(b"f", b"x");
        let image = belljar_testkit::image::image_of(&t, 1);
        let number_space = Image::open(&image).expect("image").number_space();
        let bits: Vec<AtomicU64> = (0..ReadSet::words_for(number_space).max(1))
            .map(|_| AtomicU64::new(0))
            .collect();
        let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
        let mut table = Box::new(belljar_linux::Processes::NEW);
        let mut program = vec![0u8; ARENA as usize];
        let heap =
            belljar_linux::Heap::new(PROGRAM_BASE, PROGRAM_BASE + ARENA).expect("an aligned arena");
        let mut s = Sentry::new(
            Image::open(&image).expect("image"),
            SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image),
            ReadSet::new(&bits, &misses),
            &mut table,
        )
        .with_heap(heap);
        let calls = [
            nr::BRK,
            nr::MMAP,
            nr::MUNMAP,
            nr::MREMAP,
            nr::MPROTECT,
            nr::MADVISE,
        ];
        let mut now = 0u64;
        for _ in 0..2_000 {
            now += cases.below(1000);
            s.at(now);
            let call = calls[cases.below(calls.len() as u64) as usize];
            let mut args = [0u64; 6];
            for a in args.iter_mut() {
                *a = match cases.below(5) {
                    0 => PROGRAM_BASE + cases.below(ARENA + 4096),
                    1 => cases.below(1 << 24),
                    2 => (-1i64) as u64,
                    3 => PROGRAM_BASE + (cases.below(ARENA / 4096) * 4096),
                    _ => cases.number(),
                };
            }
            // mmap's arguments: length, protection, flags, descriptor (the fields after the hint).
            if call == nr::MMAP {
                args[1] = cases.below(1 << 22);
                args[2] = [3u64, 1, 2, 0x20 | 2, 0x10 | 0x22][cases.below(5) as usize];
                args[3] = [0x22u64, 0x20 | 2, 2][cases.below(3) as usize];
                args[4] = [(-1i64) as u64, 3][cases.below(2) as usize];
            }
            let Step::Return(v) = s.syscall(call, args) else {
                panic!("seed {seed}: a memory call was forwarded");
            };
            if call == nr::MMAP || call == nr::BRK {
                if v >= 0 {
                    let v = v as u64;
                    assert!(
                        v.is_multiple_of(4096) || call == nr::BRK,
                        "seed {seed}: mmap gave {v:#x}, not page aligned"
                    );
                    assert!(
                        (PROGRAM_BASE..=PROGRAM_BASE + ARENA).contains(&v),
                        "seed {seed}: call {call} gave {v:#x} outside the arena"
                    );
                } else {
                    assert!(
                        ERRNOS.contains(&-v),
                        "seed {seed}: call {call} gave errno {}, not one of the calls'",
                        -v
                    );
                }
            } else {
                assert!(
                    v == 0 || ERRNOS.contains(&-v),
                    "seed {seed}: call {call} gave {v}, not 0 or an errno"
                );
            }
        }
    }
}
