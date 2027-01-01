//! Test doubles and test programs for poet-vm.
//!
//! The programs are aarch64 Linux executables, built by `build.rs` from `programs/*.c` with raw
//! system calls, so they need no C library: static, and two position-independent ones. They, and the contract that runs them, exist
//! only in a build for macOS on Apple silicon, the one platform that runs them now; the fake
//! platform exists everywhere.

#![warn(missing_docs)]

/// Fakes, generators and contracts for `poet-vm-image` and `poet-vm-layer`.
pub mod image;

/// Creates a fresh, unique temporary scratch directory under `std::env::temp_dir()` named with
/// `prefix`, the current process ID, a monotonic counter, and `name`.
pub fn scratch_dir(prefix: &str, name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let dir = std::env::temp_dir().join(format!("{prefix}-{pid}-{id}-{name}"));
        match std::fs::create_dir(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => panic!("cannot create scratch folder {}: {e}", dir.display()),
        }
    }
}

/// Reads every file under the working directory, the whole of each, and prints the file count,
/// the bytes and a checksum: `files=N bytes=N sum=N`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const READ_TREE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/read_tree.elf"));
/// Writes the file named by its first argument to standard output.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const CAT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cat.elf"));

/// A sealed reader and its child use the same inherited descriptor.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SCOPED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/scoped.elf"));
/// Sockets whose connections leave the world; its first argument names the case, listed in
/// `programs/link.c`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const LINK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/link.elf"));
/// The first program's start and its standard streams (ADR hf8d): `cwd`, `streams`, `slow`
/// (listed in `programs/stdio.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const STDIO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/stdio.elf"));
/// A terminal the caller gives (ADR hku3): `attrs`, `signal` (listed in `programs/tty.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const TTY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/tty.elf"));
/// Seeded, unprivileged Linux comparison across fresh and reset worlds.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const REPLAY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/replay.elf"));
/// Writes one line, and ends with status 42.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EXIT_STATUS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exit_status.elf"));
/// Makes system call 1000, which no part of poet-vm answers.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const UNKNOWN_CALL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/unknown_call.elf"));
/// Writes to the sentry's own memory, and so faults.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FAULT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fault.elf"));
/// Makes 400,000 calls that the sentry answers at once, and prints their ticks.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const BENCH_CALLS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bench_calls.elf"));
/// Writes a marker into its memory, or counts the markers a world finds.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const RESIDUE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/residue.elf"));
/// Fills the SIMD registers, makes system calls, and ends with status 10 if any register changed,
/// or 0 and the line `simd kept` if all were kept.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SIMD_KEPT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/simd_kept.elf"));

/// The memory calls of the sentry: every check prints its name and whether it held, and
/// the exit status is the number that failed.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap.elf"));

/// A 16 MiB mapping freed and kept free for a while, then checked to read as zero.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP_RELEASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap_release.elf"));

/// A loop of 60 MiB mappings, freed and touched, as many times as its argument.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const HEAP_LOOP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/heap_loop.elf"));

/// Maps 56 MiB, touches it, and writes it in one call: the host reads all of it.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_big.elf"));

/// Maps 56 MiB, touches it, and writes it in 4 KiB calls: the host serves each one.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_SMALL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_small.elf"));

/// A burst of writes through the ring when the host has it on: `write_ring N [GAP]`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_RING: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_ring.elf"));
/// Writes to the ring's address, which must fault: a program cannot forge a request.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const RING_FORGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ring_forge.elf"));

/// Writes a tree in the world's layer: a folder, files, a rename, a symlink, a removal and an image
/// file changed; prints each check, and ends with the number that failed.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const WRITE_TREE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/write_tree.elf"));
/// Makes a FIFO in the world's layer and opens it at its path from two processes, each way, with
/// and without waiting, and both ends at once; prints each check, and ends with the number that
/// failed.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FIFO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fifo.elf"));
/// Writes `MIB` MiB to `big.bin`, then reads it back and checks it: `spill_big MIB`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SPILL_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spill_big.elf"));
/// Reads every file twice, by mapping it or by reading it, and prints each pass's ticks as JSON:
/// `map_files [map|read]`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const MAP_FILES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/map_files.elf"));

/// The sentry's copies at every alignment and length, and a fork's block copies:
/// `copies read FILE` over a file whose byte i is `i * 7 % 253`, or `copies fork`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const COPIES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/copies.elf"));
/// A file mapping at an address the image's own mapping cannot show: `map_shift
/// shift|write|unmap|fork|stdout|threads|reuse` over `/d/big.bin` (listed in
/// `programs/map_shift.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const MAP_SHIFT: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/map_shift.elf"));

/// A world to clone: `pause MIB` fills MIB MiB, prints `ready MIB` and reads its standard input,
/// where a snapshot keeps it; then `r` prints a checksum of the memory, `w K` writes its first K
/// MiB, `s MS` sleeps and `t` prints the guest's ticks (listed in `programs/pause.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PAUSE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pause.elf"));

/// Prints what a deterministic world fixes (ADR h5d2): its clocks, random bytes, `AT_RANDOM`, the
/// CPUs and memory it is told of, and the lines of four threads that sleep and race on a counter;
/// `determinism counter` reads the counter register itself (listed in `programs/determinism.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const DETERMINISM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/determinism.elf"));
/// Exercises hardware memory page protections (RO, NX, W^X) and `PROT_NONE`/thread/stack guard
/// pages; its first argument selects the case (`programs/protections.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PROTECTIONS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/protections.elf"));
/// Measures post-trap L1D/L2/DTLB recovery and serialized trap latency across `pure`, `sentry`,
/// and `vmexit` modes with deterministic pointer-chase checksums (`programs/recovery_probe.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const RECOVERY_PROBE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/recovery_probe.elf"));

/// Maps `MIB` MiB, touches each page, and prints the touch's ticks as JSON; `touch_big MIB u`
/// reads an address nothing maps, which must fault.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const TOUCH_BIG: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/touch_big.elf"));
/// Starts threads with raw `clone`, joins them through the futex, and ends the world from a
/// thread; its first argument names the case, listed in `programs/threads.c`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const THREADS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/threads.elf"));

/// Replaces itself with the program its first argument names, or with itself N times (`exec
/// chain N`), with the environment `FROM=exec`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EXEC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exec.elf"));
/// Prints whether it started with every register clear, then its arguments and environment, a
/// line each.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const ARGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/args.elf"));
/// Prints `AT_HWCAP` and `AT_HWCAP2` from its auxiliary vector, a line each, in decimal.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const AUXV: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/auxv.elf"));
/// Pipes and duplicates: its first argument is the case, `self`, `threads N` or
/// `bench M` (listed in `programs/pipes.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIPES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pipes.elf"));
/// Event counters, epoll sets and a JIT's cache instructions: its first argument is
/// the case, `wait`, `cache` or `bench M` (listed in `programs/events.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const EVENTS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/events.elf"));
/// inotify in a world with a layer: its first argument is the case, `watch`,
/// `bench M` or `plain M` (listed in `programs/inotify.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const INOTIFY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/inotify.elf"));
/// Processes: `vfork` and `execve` of itself by its `argv[0]`, then `wait4`; its first
/// argument is the case, `status N`, `shared`, `concurrent N`, `threads`, `futex` or `bench M`
/// (listed in `programs/spawn.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SPAWN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/spawn.elf"));
/// `fork`: a child in a copy of its parent's memory, shared until one writes; its
/// first argument is the case, `private`, `many N`, `chain`, `calls`, `ids`, `exec`, `memory`,
/// `tables`, `threads`, `bench M MIB` or `touch MIB` (listed in `programs/fork.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FORK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/fork.elf"));
/// The devices under `/dev` on the hypervisor: it prints `devices ok`, or exits with
/// the number of the check that failed (`programs/devices.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const DEVICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/devices.elf"));
/// Signals: a handler's frame, `rt_sigreturn`, a wait cut short and the default actions;
/// its first argument is `handler`, `eintr`, `restart`, `sleep`, `mask`, `kill`, `pipe`, `chld`,
/// `chldsleep`, `altstack` or `bench M` (listed in `programs/signals.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const SIGNALS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/signals.elf"));
/// The registers a program starts with: prints which general, SIMD and system
/// registers are not zero; `fill` leaves a marker in them, `thread` checks a thread's SIMD
/// registers (listed in `programs/regs_at_start.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const REGS_AT_START: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/regs_at_start.elf"));

/// A program that never ends on its own, for the cancel of a run: `spin` loops with no call, `sleep` sleeps in
/// `nanosleep`, `threads` spins on two threads while the first sleeps. Prints `started`. `work N`
/// alone ends: N million rounds of arithmetic with no call, a fixed load to time.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FOREVER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/forever.elf"));
/// Locks between processes: its first argument is the case, `flock`, `record`,
/// `deadlock`, `exit` or `bench N`, then the file to lock (listed in `programs/locks.c`).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const LOCKS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/locks.elf"));

/// The programs `exit_status`, `heap`, `threads`, `fork`, `exec`, `args` and `fault` linked at
/// 0x10000, as Go links its programs, below the sentry's block: the name is the source's. The
/// same code as the programs above, at another address.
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
    (
        "fault",
        include_bytes!(concat!(env!("OUT_DIR"), "/fault_low.elf")),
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
/// checks the auxiliary vector, prints each check, and jumps to the program.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIE_INTERP: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pie_interp.elf"));
/// A position-independent program that names [`PIE_INTERP`] at [`INTERP_PATH`] as its
/// interpreter, and prints `main: ok`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PIE_MAIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pie_main.elf"));
/// The path [`PIE_MAIN`] names as its interpreter.
pub const INTERP_PATH: &str = "/lib/ld-poet-vm-test.so";

/// Every program, by the name its source has.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const PROGRAMS: &[(&str, &[u8])] = &[
    ("read_tree", READ_TREE),
    ("cat", CAT),
    ("exit_status", EXIT_STATUS),
    ("replay", REPLAY),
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
    ("fifo", FIFO),
    ("spill_big", SPILL_BIG),
    ("map_files", MAP_FILES),
    ("map_shift", MAP_SHIFT),
    ("copies", COPIES),
    ("protections", PROTECTIONS),
    ("recovery_probe", RECOVERY_PROBE),
    ("pie_interp", PIE_INTERP),
    ("pie_main", PIE_MAIN),
];

use std::collections::VecDeque;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use poet_vm::Cancel;
use poet_vm::{Error, Outcome, Platform, ReadSummary, Snapshot, World};

/// A platform that gives back what it is told, and fails on demand: the test double of the port.
/// Each `run` takes the next scripted answer; a run with none left is an error the test sees.
#[derive(Default)]
pub struct ScriptedPlatform {
    answers: VecDeque<Result<Outcome, Error>>,
    snapshot_answers: VecDeque<Result<Snapshot, Error>>,
    /// Each world the platform was asked to run, in order.
    pub runs: Vec<World>,
    /// Each world the platform was asked to keep, with the path asked for, in order.
    pub snapshots: Vec<(World, std::path::PathBuf)>,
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

    /// Queues the answer of the next snapshot.
    pub fn then_snapshot(mut self, answer: Result<Snapshot, Error>) -> ScriptedPlatform {
        self.snapshot_answers.push_back(answer);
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
            peak_memory: 4 << 20,
            counts: None,
        })
    }
}

impl Platform for ScriptedPlatform {
    fn run(&mut self, world: &World) -> Result<Outcome, Error> {
        self.runs.push(world.clone());
        poet_vm::preflight(world, poet_vm::Operation::Run)?;
        self.answers.pop_front().unwrap_or(Err(Error::Host {
            call: "no scripted answer",
        }))
    }

    fn snapshot(&mut self, world: &World, path: &std::path::Path) -> Result<Snapshot, Error> {
        self.snapshots.push((world.clone(), path.to_path_buf()));
        poet_vm::preflight(world, poet_vm::Operation::Snapshot { ring: false })?;
        self.snapshot_answers
            .pop_front()
            .unwrap_or(Err(Error::Host {
                call: "no scripted answer",
            }))
    }
}

/// The part of the contract every platform passes, on every system, the scripted one included:
/// what a platform refuses before a world runs, each by its own error, leaving no file behind.
/// `program` is a program that ends at once, which a platform that refuses never starts; `image`
/// is an image the platform can open.
///
/// The rest of the contract runs programs, so it is [`check_platform_contract`], on a platform
/// that runs them.
pub fn check_refusals(platform: &mut dyn Platform, program: &[u8], image: &std::path::Path) {
    let world = || World::new(program.to_vec()).image(image);
    assert_eq!(
        platform.run(&World::new(program.to_vec())),
        Err(Error::Host { call: "no image" })
    );
    let temp = |name: &str| {
        std::env::temp_dir().join(format!(
            "poet-vm-contract-refusal-{}-{name}",
            std::process::id()
        ))
    };

    let cancel = poet_vm::Cancel::new();
    cancel.cancel();
    let layer = temp("cancelled");
    assert_eq!(
        platform.run(&world().layer(&layer).cancelled_by(&cancel)),
        Err(Error::Cancelled),
        "a cancel before the run ends it"
    );
    assert!(!layer.exists(), "a cancelled run leaves no layer file");

    assert!(
        matches!(
            platform.run(&World::new(program.to_vec()).image(image.with_extension("missing"))),
            Err(Error::ImageUnreadable { .. })
        ),
        "an image that does not exist is refused, not run with nothing"
    );

    // A run makes its layer and never replaces a file.
    let taken = temp("taken");
    std::fs::write(&taken, b"keep me").expect("a file to be taken");
    let refused = platform.run(&world().layer(&taken));
    let kept = std::fs::read(&taken).expect("the file is still there");
    let _ = std::fs::remove_file(&taken);
    assert!(
        matches!(refused, Err(Error::LayerExists { .. })),
        "a layer file that exists is refused"
    );
    assert_eq!(kept, b"keep me", "and left as it was");

    let missing = temp("missing.snapshot");
    assert!(matches!(
        platform.run(&World::clone_of(&missing).image(image).deterministic(1)),
        Err(Error::SnapshotRefused { .. })
    ));
    assert!(
        matches!(
            platform.run(&World::clone_of(&missing).image(image)),
            Err(Error::SnapshotUnreadable { .. })
        ),
        "a snapshot that is not there is refused"
    );
    let layer = temp("clone-layer");
    assert!(
        matches!(
            platform.run(&World::clone_of(&missing).image(image).resume_layer(&layer)),
            Err(Error::SnapshotRefused { .. })
        ),
        "a clone resuming an existing layer is refused"
    );
    assert!(!layer.exists(), "and makes no layer file");

    let kept = temp("layer.snapshot");
    assert!(
        matches!(
            platform.snapshot(&world().resume_layer(&layer), &kept),
            Err(Error::SnapshotRefused { .. })
        ),
        "a world resuming an existing layer is not kept"
    );
    assert!(
        !kept.exists() && !layer.exists(),
        "a refused snapshot writes nothing"
    );
}

/// The contract every platform that runs programs passes: the same world gives the same answers
/// on each. Runs the programs of this crate with the image at `image`, and checks what each must
/// give, and [`check_refusals`]. A platform that fails any of these is not a platform of poet-vm.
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

    check_refusals(platform, EXIT_STATUS, image);
    check_cancels(platform, image);
    check_clones(platform, image);

    // A deterministic world (ADR h5d2) gives the same output each time.
    let det = World::new(DETERMINISM.to_vec())
        .image(image)
        .deterministic(3);
    let first = platform.run(&det).expect("a deterministic world runs");
    assert_eq!(first.status, 0);
    check_workers(std::str::from_utf8(&first.output).expect("determinism prints text"));
    let second = platform.run(&det).expect("again");
    assert_eq!(second.status, 0);
    assert_eq!(
        second.output, first.output,
        "the same deterministic world gives the same output"
    );
}

/// Model the work in determinism.c without choosing an order between workers.
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn check_workers(output: &str) {
    let mut next = [0; 4];
    let mut joined = false;
    for line in output.lines() {
        if let Some(record) = line.strip_prefix("thread ") {
            assert!(!joined, "worker output after the join");
            let (id, step) = record.split_once(" line ").expect("worker record");
            let id: usize = id.parse().expect("worker number");
            assert!((1..=4).contains(&id), "unknown worker {id}");
            assert_eq!(
                step,
                next[id - 1].to_string(),
                "worker {id} ran out of order"
            );
            next[id - 1] += 1;
        } else if line.starts_with("counter=") {
            assert!(!joined, "duplicate counter");
            assert_eq!(next, [3; 4], "each worker finishes three steps");
            assert_eq!(line, "counter=12", "each step adds one");
            joined = true;
        }
    }
    assert!(joined, "missing counter");
}

/// Clones of a running world (ADR pn7j): a clone goes on from where its world waited, with its own
/// input, and gives what the whole run gives after the wait; another clone does not see its writes.
/// A platform set up so that it keeps no world (such as one with the ring on) refuses with
/// `SnapshotRefused` and writes nothing.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn check_clones(platform: &mut dyn Platform, image: &std::path::Path) {
    let path =
        std::env::temp_dir().join(format!("poet-vm-contract-{}.snapshot", std::process::id()));
    let pause = || {
        World::new(PAUSE.to_vec())
            .image(image)
            .args(vec![b"pause".to_vec(), b"2".to_vec()])
    };
    let kept = match platform.snapshot(&pause(), &path) {
        Err(Error::SnapshotRefused { .. }) => {
            assert!(!path.exists(), "a refused snapshot writes nothing");
            return;
        }
        kept => kept.expect("the world is kept"),
    };
    assert_eq!(kept.output, b"ready 2\n", "the output before the wait");
    let whole = platform
        .run(&pause().input(b"w 1 r".to_vec()))
        .expect("the world from its start");
    let writer = platform
        .run(&World::clone_of(&path).image(image).input(b"w 1 r".to_vec()))
        .expect("a clone");
    let reader = platform
        .run(&World::clone_of(&path).image(image).input(b"r".to_vec()))
        .expect("another clone");
    let fresh = platform
        .run(&pause().input(b"r".to_vec()))
        .expect("the world from its start, reading");
    let _ = std::fs::remove_file(&path);
    let after = |out: &[u8]| [&b"ready 2\n"[..], out].concat();
    assert_eq!(
        after(&writer.output),
        whole.output,
        "a clone gives what the whole run gives after the wait"
    );
    assert_eq!(
        after(&reader.output),
        fresh.output,
        "a clone starts from the snapshot, not from another clone's writes"
    );
}

/// The cancel during a run: it ends the run with `Cancelled`, leaves no layer file, and the
/// platform runs the next world as before. A cancel before the run is in [`check_refusals`].
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn check_cancels(platform: &mut dyn Platform, image: &std::path::Path) {
    let layer = |name: &str| {
        std::env::temp_dir().join(format!(
            "poet-vm-contract-cancel-{}-{name}",
            std::process::id()
        ))
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "missing counter")]
    fn two_empty_runs_cannot_establish_determinism() {
        check_workers("");
    }

    #[test]
    #[should_panic(expected = "worker 2 ran out of order")]
    fn a_repeated_step_is_not_progress() {
        check_workers("thread 2 line 0\nthread 1 line 0\nthread 2 line 0\n");
    }

    /// A file the scripted platform takes for an image: it opens nothing.
    fn image(name: &str) -> std::path::PathBuf {
        let path =
            std::env::temp_dir().join(format!("poet-vm-testkit-{}-{name}.img", std::process::id()));
        std::fs::write(&path, b"an image").expect("an image file");
        path
    }

    #[test]
    fn the_scripted_platform_passes_the_refusals_of_the_contract() {
        let image = image("refusals");
        let mut platform = ScriptedPlatform::new();
        check_refusals(&mut platform, b"a program", &image);
        let _ = std::fs::remove_file(&image);
    }

    #[test]
    fn a_scripted_resume_can_use_an_existing_layer_but_a_fresh_run_cannot() {
        let input = image("resume-base");
        let saved = image("resume-layer");
        let mut platform = ScriptedPlatform::new().then(ScriptedPlatform::ok(7, b"out"));
        let world = World::new(b"p".to_vec()).image(&input);
        assert!(matches!(
            platform.run(&world.clone().layer(&saved)),
            Err(Error::LayerExists { .. })
        ));
        let out = platform.run(&world.resume_layer(&saved)).unwrap();
        assert_eq!(out.status, 7);
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(saved).unwrap();
    }

    #[test]
    fn a_refused_world_takes_no_scripted_answer() {
        let image = image("answers");
        let mut platform = ScriptedPlatform::new().then(ScriptedPlatform::ok(7, b"out"));
        let missing = World::new(b"p".to_vec()).image(image.with_extension("missing"));
        assert!(matches!(
            platform.run(&missing),
            Err(Error::ImageUnreadable { .. })
        ));
        let out = platform
            .run(&World::new(b"p".to_vec()).image(&image))
            .expect("the scripted answer");
        assert_eq!((out.status, out.output.as_slice()), (7, &b"out"[..]));
        assert_eq!(platform.runs.len(), 2, "both worlds are recorded");
        let _ = std::fs::remove_file(&image);
    }
}
