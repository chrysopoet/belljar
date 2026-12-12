//! Test doubles and test programs for belljar.
//!
//! The programs are aarch64 Linux executables, built by `build.rs` from `programs/*.c` with raw
//! system calls, so they need no C library: static, and two position-independent ones (ADR 0027). They, and the contract that runs them, exist
//! only in a build for macOS on Apple silicon, the one platform that runs them now; the fake
//! platform exists everywhere.

#![warn(missing_docs)]

/// Reads every file under the working directory, the whole of each, and prints the file count,
/// the bytes and a checksum: `files=N bytes=N sum=N`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const READ_TREE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/read_tree.elf"));
/// Writes the file named by its first argument to standard output.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const CAT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cat.elf"));
/// Writes one line, and ends with status 42.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EXIT_STATUS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exit_status.elf"));
/// Makes system call 1000, which no part of belljar answers.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const UNKNOWN_CALL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/unknown_call.elf"));
/// Writes to the sentry's own memory, and so faults.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FAULT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fault.elf"));
/// Makes 400,000 calls that the sentry answers at once, and prints their ticks.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const BENCH_CALLS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bench_calls.elf"));
/// Writes a marker into its memory, or counts the markers a world finds (ADR 0014, decision 3).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const RESIDUE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/residue.elf"));
/// Fills the SIMD registers, makes system calls, and ends with status 10 if any register changed,
/// or 0 and the line `simd kept` if all were kept.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SIMD_KEPT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/simd_kept.elf"));

/// The memory calls of the sentry (ADR 0010): every check prints its name and whether it held, and
/// the exit status is the number that failed.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap.elf"));

/// A 16 MiB mapping freed and kept free for a while, then checked to read as zero.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP_RELEASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap_release.elf"));

/// A loop of 60 MiB mappings, freed and touched, as many times as its argument.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP_LOOP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap_loop.elf"));

/// Maps 56 MiB, touches it, and writes it in one call: the host reads all of it (ADR 0019).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_big.elf"));

/// Maps 56 MiB, touches it, and writes it in 4 KiB calls: the host serves each one (ADR 0020).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_SMALL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_small.elf"));

/// A burst of writes through the ring when the host has it on (ADR 0021): `write_ring N [GAP]`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_RING: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_ring.elf"));
/// Writes to the ring's address, which must fault: a program cannot forge a request (ADR 0021).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const RING_FORGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ring_forge.elf"));

/// Writes a tree in the world's layer: a folder, files, a rename, a symlink, a removal and an image
/// file changed; prints each check, and ends with the number that failed (ADR 0023).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_TREE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_tree.elf"));
/// Writes `MIB` MiB to `big.bin`, then reads it back and checks it: `spill_big MIB` (ADR 0023).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SPILL_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spill_big.elf"));
/// Reads every file twice, by mapping it or by reading it, and prints each pass's ticks as JSON:
/// `map_files [map|read]` (ADR 0026).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const MAP_FILES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/map_files.elf"));

/// The sentry's copies at every alignment and length, and a fork's block copies (ADR 0082):
/// `copies read FILE` over a file whose byte i is `i * 7 % 253`, or `copies fork`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const COPIES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/copies.elf"));
/// A file mapping at an address the image's own mapping cannot show (ADR 0074): `map_shift
/// shift|write|unmap|fork|stdout|threads|reuse` over `/d/big.bin` (listed in
/// `programs/map_shift.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const MAP_SHIFT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/map_shift.elf"));

/// Maps `MIB` MiB, touches each page, and prints the touch's ticks as JSON; `touch_big MIB u`
/// reads an address nothing maps, which must fault (ADR 0029).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const TOUCH_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/touch_big.elf"));
/// Starts threads with raw `clone`, joins them through the futex, and ends the world from a
/// thread (ADR 0030); its first argument names the case, listed in `programs/threads.c`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const THREADS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/threads.elf"));

/// Replaces itself with the program its first argument names, or with itself N times (`exec
/// chain N`), with the environment `FROM=exec` (ADR 0032).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EXEC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exec.elf"));
/// Prints whether it started with every register clear, then its arguments and environment, a
/// line each (ADR 0032).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const ARGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/args.elf"));
/// Pipes and duplicates (ADR 0033): its first argument is the case, `self`, `threads N` or
/// `bench M` (listed in `programs/pipes.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIPES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pipes.elf"));
/// Event counters, epoll sets and a JIT's cache instructions (ADR 0061): its first argument is
/// the case, `wait`, `cache` or `bench M` (listed in `programs/events.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EVENTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/events.elf"));
/// inotify in a world with a layer (ADR 0072): its first argument is the case, `watch`,
/// `bench M` or `plain M` (listed in `programs/inotify.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const INOTIFY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/inotify.elf"));
/// Processes (ADR 0034): `vfork` and `execve` of itself by its `argv[0]`, then `wait4`; its first
/// argument is the case, `status N`, `shared`, `concurrent N`, `threads`, `futex` or `bench M`
/// (listed in `programs/spawn.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SPAWN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spawn.elf"));
/// `fork` (ADR 0038): a child in a copy of its parent's memory, shared until one writes; its
/// first argument is the case, `private`, `many N`, `chain`, `calls`, `ids`, `exec`, `memory`,
/// `tables`, `threads`, `bench M MIB` or `touch MIB` (listed in `programs/fork.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FORK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fork.elf"));
/// The devices under `/dev` on the hypervisor (ADR 0044): it prints `devices ok`, or exits with
/// the number of the check that failed (`programs/devices.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const DEVICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/devices.elf"));
/// Signals (ADR 0039): a handler's frame, `rt_sigreturn`, a wait cut short and the default actions;
/// its first argument is `handler`, `eintr`, `restart`, `sleep`, `mask`, `kill`, `pipe`, `chld`,
/// `chldsleep`, `altstack` or `bench M` (listed in `programs/signals.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SIGNALS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/signals.elf"));
/// The registers a program starts with (ADR 0036): prints which general, SIMD and system
/// registers are not zero; `fill` leaves a marker in them, `thread` checks a thread's SIMD
/// registers (listed in `programs/regs_at_start.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const REGS_AT_START: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/regs_at_start.elf"));

/// A program that never ends on its own, for the cancel of a run (ADR 0056): `spin` loops with no call, `sleep` sleeps in
/// `nanosleep`, `threads` spins on two threads while the first sleeps. Prints `started`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FOREVER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/forever.elf"));
/// Locks between processes (ADR 0066): its first argument is the case, `flock`, `record`,
/// `deadlock`, `exit` or `bench N`, then the file to lock (listed in `programs/locks.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const LOCKS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/locks.elf"));

/// The programs `exit_status`, `heap`, `threads`, `fork`, `exec` and `args` linked at 0x400000, as
/// a program built without `-pie` is, below the sentry's block (ADR 0045): the name is the
/// source's. The same code as the programs above, at another address.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const LOW_PROGRAMS: &[(&str, &[u8])] = &[
    (
        "exit_status",
        include_bytes!(concat!(env!("OUT_DIR"), "/exit_status_low.elf")),
    ),
    (
        "heap",
        include_bytes!(concat!(env!("OUT_DIR"), "/heap_low.elf")),
    ),
    (
        "threads",
        include_bytes!(concat!(env!("OUT_DIR"), "/threads_low.elf")),
    ),
    (
        "fork",
        include_bytes!(concat!(env!("OUT_DIR"), "/fork_low.elf")),
    ),
    (
        "exec",
        include_bytes!(concat!(env!("OUT_DIR"), "/exec_low.elf")),
    ),
    (
        "args",
        include_bytes!(concat!(env!("OUT_DIR"), "/args_low.elf")),
    ),
];

/// The program `name` of [`LOW_PROGRAMS`].
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn low(name: &str) -> &'static [u8] {
    LOW_PROGRAMS
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no low program {name}"))
        .1
}

/// A stand-in for a dynamic loader: a position-independent program with no interpreter, which
/// checks the auxiliary vector, prints each check, and jumps to the program (ADR 0027).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIE_INTERP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pie_interp.elf"));
/// A position-independent program that names [`PIE_INTERP`] at [`INTERP_PATH`] as its
/// interpreter, and prints `main: ok` (ADR 0027).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIE_MAIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pie_main.elf"));
/// The path [`PIE_MAIN`] names as its interpreter.
pub const INTERP_PATH: &str = "/lib/ld-belljar-test.so";

/// Every program, by the name its source has.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PROGRAMS: &[(&str, &[u8])] = &[
    ("read_tree", READ_TREE),
    ("cat", CAT),
    ("exit_status", EXIT_STATUS),
    ("unknown_call", UNKNOWN_CALL),
    ("fault", FAULT),
    ("bench_calls", BENCH_CALLS),
    ("write_ring", WRITE_RING),
    ("ring_forge", RING_FORGE),
    ("residue", RESIDUE),
    ("simd_kept", SIMD_KEPT),
    ("heap", HEAP),
    ("heap_release", HEAP_RELEASE),
    ("heap_loop", HEAP_LOOP),
    ("write_big", WRITE_BIG),
    ("write_small", WRITE_SMALL),
    ("touch_big", TOUCH_BIG),
    ("threads", THREADS),
    ("exec", EXEC),
    ("args", ARGS),
    ("pipes", PIPES),
    ("events", EVENTS),
    ("inotify", INOTIFY),
    ("spawn", SPAWN),
    ("fork", FORK),
    ("signals", SIGNALS),
    ("devices", DEVICES),
    ("regs_at_start", REGS_AT_START),
    ("forever", FOREVER),
    ("locks", LOCKS),
    ("write_tree", WRITE_TREE),
    ("spill_big", SPILL_BIG),
    ("map_files", MAP_FILES),
    ("map_shift", MAP_SHIFT),
    ("copies", COPIES),
    ("pie_interp", PIE_INTERP),
    ("pie_main", PIE_MAIN),
];

use std::collections::VecDeque;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use belljar::Cancel;
use belljar::{Error, Outcome, Platform, ReadSummary, World};

/// A platform that gives back what it is told, and fails on demand: the test double of the port.
/// Each `run` takes the next scripted answer; a run with none left is an error the test sees.
#[derive(Default)]
pub struct ScriptedPlatform {
    answers: VecDeque<Result<Outcome, Error>>,
    /// Each world the platform was asked to run, in order.
    pub runs: Vec<World>,
}

impl ScriptedPlatform {
    /// A platform with no answers yet.
    pub fn new() -> ScriptedPlatform {
        ScriptedPlatform::default()
    }

    /// Queues the answer of the next run.
    pub fn then(mut self, answer: Result<Outcome, Error>) -> ScriptedPlatform {
        self.answers.push_back(answer);
        self
    }

    /// A successful outcome with this status and output.
    pub fn ok(status: i32, output: &[u8]) -> Result<Outcome, Error> {
        Ok(Outcome {
            status,
            output: output.to_vec(),
            exits: 2,
            reads: ReadSummary::default(),
            elapsed_ticks: 1000,
            frequency_hz: 24_000_000,
            spills: 0,
            spilled_bytes: 0,
            counts: None,
        })
    }
}

impl Platform for ScriptedPlatform {
    fn run(&mut self, world: &World) -> Result<Outcome, Error> {
        self.runs.push(world.clone());
        self.answers.pop_front().unwrap_or(Err(Error::Host {
            call: "no scripted answer",
        }))
    }
}

/// The contract every platform passes: the same world gives the same answers on each. Runs the
/// programs of this crate with the image at `image`, and checks what each must give. A platform
/// that fails any of these is not a platform of belljar.
///
/// `image` is a carboy image of a tree holding `README.md` with the bytes `hello\n`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub fn check_platform_contract(platform: &mut dyn Platform, image: &std::path::Path) {
    let echo = World::new(EXIT_STATUS.to_vec()).image(image);
    let out = platform.run(&echo).expect("the exit-status program runs");
    assert_eq!(out.status, 42, "the program's status is the run's status");
    assert_eq!(
        out.output, b"exiting\n",
        "the program's output is what it wrote"
    );

    let cat = World::new(CAT.to_vec())
        .image(image)
        .args(vec![b"cat".to_vec(), b"README.md".to_vec()]);
    let out = platform.run(&cat).expect("cat runs");
    assert_eq!(
        out.output, b"hello\n",
        "a file of the image reads as its bytes"
    );
    assert_eq!(out.status, 0);

    let simd = World::new(SIMD_KEPT.to_vec()).image(image);
    let out = platform.run(&simd).expect("the SIMD program runs");
    assert_eq!(
        (out.status, out.output.as_slice()),
        (0, &b"simd kept\n"[..]),
        "a system call keeps the program's SIMD registers, as Linux does"
    );

    let unknown = World::new(UNKNOWN_CALL.to_vec()).image(image);
    assert!(
        matches!(platform.run(&unknown), Err(Error::UnknownCall { nr: 1000 })),
        "a call no part answers is refused by its number"
    );

    let fault = World::new(FAULT.to_vec()).image(image);
    assert!(
        matches!(platform.run(&fault), Err(Error::GuestFault { .. })),
        "a write to the sentry's memory is a fault"
    );

    let missing = World::new(EXIT_STATUS.to_vec()).image(image.with_extension("missing"));
    assert!(
        matches!(platform.run(&missing), Err(Error::ImageUnreadable { .. })),
        "an image that does not exist is refused, not run with nothing"
    );

    // A run makes its layer and never replaces a file (ADR 0054).
    let taken = std::env::temp_dir().join(format!("belljar-contract-layer-{}", std::process::id()));
    std::fs::write(&taken, b"keep me").expect("a file to be taken");
    let world = World::new(EXIT_STATUS.to_vec()).image(image).layer(&taken);
    let refused = platform.run(&world);
    let kept = std::fs::read(&taken).expect("the file is still there");
    let _ = std::fs::remove_file(&taken);
    assert!(
        matches!(refused, Err(Error::LayerExists { .. })),
        "a layer file that exists is refused"
    );
    assert_eq!(kept, b"keep me", "and left as it was");

    check_cancels(platform, image);
}

/// The cancel of a run (ADR 0056): a cancel before or during a run ends it with
/// `Cancelled`, leaves no layer file, and the platform runs the next world as before.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn check_cancels(platform: &mut dyn Platform, image: &std::path::Path) {
    let layer = |name: &str| {
        std::env::temp_dir().join(format!(
            "belljar-contract-cancel-{}-{name}",
            std::process::id()
        ))
    };
    let before = Cancel::new();
    before.cancel();
    let path = layer("before");
    let world = World::new(EXIT_STATUS.to_vec())
        .image(image)
        .layer(&path)
        .cancelled_by(&before);
    assert_eq!(
        platform.run(&world),
        Err(Error::Cancelled),
        "a cancel before the run ends it"
    );
    assert!(!path.exists(), "a cancelled run leaves no layer file");

    for mode in ["spin", "sleep", "threads"] {
        let cancel = Cancel::new();
        let path = layer(mode);
        let world = World::new(FOREVER.to_vec())
            .image(image)
            .layer(&path)
            .args(vec![b"forever".to_vec(), mode.as_bytes().to_vec()])
            .cancelled_by(&cancel);
        // The layer file is made before the program starts: once it is there, the run is under
        // way, and the program never ends on its own, so the cancel always meets a running world.
        let canceller = {
            let (cancel, path) = (cancel.clone(), path.clone());
            std::thread::spawn(move || {
                let start = std::time::Instant::now();
                while !path.exists() && start.elapsed() < std::time::Duration::from_secs(30) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                cancel.cancel();
            })
        };
        let answer = platform.run(&world);
        canceller.join().expect("the canceller");
        assert_eq!(
            answer,
            Err(Error::Cancelled),
            "a cancel during a run ({mode}) ends it"
        );
        assert!(
            !path.exists(),
            "a cancelled run ({mode}) leaves no layer file"
        );
    }

    let out = platform
        .run(&World::new(EXIT_STATUS.to_vec()).image(image))
        .expect("the next world runs");
    assert_eq!(
        out.status, 42,
        "the platform runs the next world after an cancel"
    );
}
