//! belljar runs an untrusted Linux program in a process VM: a hardware-isolated process with no
//! guest kernel, whose system calls a sentry of its own answers.
//!
//! This crate is the core: the port a platform implements, what a world is made of, what a run
//! gives back, and the errors. It depends on nothing and decides no access. A world's files are
//! the zones its caller gives it; every other crossing of its boundary goes to a port the caller
//! implements, and a run with no port refuses it.
//!
//! # Start here
//!
//! A world is a program and an image (a sealed read zone, made by carboy). A platform runs it:
//!
//! ```no_run
//! use belljar::{Platform, World};
//!
//! # fn run(platform: &mut dyn Platform, program: Vec<u8>) -> Result<(), belljar::Error> {
//! let world = World::new(program).image("project.img");
//! let outcome = platform.run(&world)?;
//! println!("{} bytes of output, status {}", outcome.output.len(), outcome.status);
//! # Ok(())
//! # }
//! ```
//!
//! A running world can be cloned: [`Platform::snapshot`] runs a world until its program waits
//! for its standard input and keeps it there in a file, and each world made with
//! [`World::clone_of`] goes on from that point, with its own input, in any process:
//!
//! ```no_run
//! use belljar::{Platform, World};
//!
//! # fn swarm(platform: &mut dyn Platform, program: Vec<u8>) -> Result<(), belljar::Error> {
//! let warm = World::new(program).image("project.img");
//! let snapshot = platform.snapshot(&warm, "warm.snapshot".as_ref())?;
//! for task in [&b"task 1\n"[..], b"task 2\n"] {
//!     let clone = World::clone_of(&snapshot.path).image("project.img").input(task.to_vec());
//!     let outcome = platform.run(&clone)?;
//!     println!("status {}", outcome.status);
//! }
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

pub mod boundary;
pub mod call;
mod checked;
pub mod streams;

pub mod signaller;
pub use checked::{Checked, CheckedParseError};
pub use signaller::{SignalWatch, Signaller, TerminalSignal};
pub use streams::{Stream, Streams};

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A world: the program to run and the zones it may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// The program, an aarch64 Linux executable: static, or with an interpreter in the image.
    pub program: Vec<u8>,
    /// The program's path in the image, when the world names it so (ADR hf8d): the platform finds
    /// it as `execve` does, from the working folder, and a `#!` script runs its interpreter with
    /// the script's path in the arguments. [`World::program`] is then unused.
    pub program_at: Option<Vec<u8>>,
    /// Its arguments, the first being its name.
    pub args: Vec<Vec<u8>>,
    /// The sealed read zone: a carboy image. The program sees it as its root.
    pub image: Option<PathBuf>,
    /// The base image the image keeps its unchanged files' data in, when it has one: an image
    /// carboy refreshed from an earlier one (ADR kpw8). The world maps both and sees one tree; the
    /// base is shared, unchanged, by every image over it.
    pub base: Option<PathBuf>,
    /// The shared images the image keeps files' data in, in the order it names them: whole carboy
    /// images, such as a root or a toolchain, that many worlds' images place at a path and keep
    /// their bytes in rather than copy them (ADR kpw8). At most 16.
    pub shared: Vec<PathBuf>,
    /// The layer the run writes, over the image: a carboy layer file made new at this path, or an
    /// earlier run's that this run goes on writing ([`World::resume_layer`]). Without one, the
    /// world is read-only and every write is `EROFS`.
    pub layer: Option<PathBuf>,
    /// Whether [`World::layer`] is an earlier run's layer over the same image, which the world
    /// sees as it was at that run's end and goes on writing (ADR rncn). A run that fails leaves
    /// it as it was.
    pub resume_layer: bool,
    /// What ends the run from outside it: once cancelled, the run ends with
    /// [`Error::Cancelled`] and leaves no layer file.
    pub cancel: Option<Cancel>,
    /// The program's standard input: a read of descriptor 0 gives these bytes, then the end,
    /// unless [`World::streams`] gives descriptor 0 a stream.
    pub input: Vec<u8>,
    /// The first program's environment, each entry `NAME=value` (ADR hf8d). Empty by default.
    pub env: Vec<Vec<u8>>,
    /// The first program's working folder, an absolute path of the image (ADR hf8d); the root
    /// when `None`. A path that is not a folder of the image is refused before the run starts.
    pub dir: Option<Vec<u8>>,
    /// The most memory the world may use, in bytes, counted in whole 2 MiB blocks (rounded down):
    /// the memory `sysinfo` and `/proc/meminfo` report, and past which the run ends with
    /// [`Error::OutOfMemory`]. The machine's memory when `None` (ADR 2qux).
    pub memory: Option<u64>,
    /// The most processors the world is told of, by `sched_getaffinity`, `/proc/cpuinfo` and
    /// `sysconf`: fewer than the platform tells by default when smaller. Its threads are not held
    /// to that many at once (ADR 2qux).
    pub cpus: Option<core::num::NonZeroU32>,
    /// Absolute paths of the image that take no write, as a folder mounted read-only takes none
    /// (ADR rncn): a change at or under one is `EROFS`, while the rest of the layer takes changes.
    /// A path that is not absolute, or a list too long for the sentry's area, is refused before
    /// the run with [`Error::ReadOnlyPathRefused`].
    pub read_only: Vec<Vec<u8>>,
    /// Standard streams of the host for descriptors 0 to 2 (ADR hf8d). Without them, the output of
    /// 1 and 2 is kept together in [`Outcome::output`] and given when the run ends.
    pub streams: Option<Streams>,
    /// What sends signals into the world from outside, as a terminal does (ADR hku3).
    pub signals: Option<Signaller>,
    /// The snapshot this world goes on from, made by [`Platform::snapshot`]: the world is a
    /// clone, with no program of its own, and its image must be the snapshot's.
    pub clone_of: Option<PathBuf>,
    /// The snapshot file of a clone as a platform saw it when it checked or wrote it
    /// ([`Snapshot::checked`]): a platform that finds the file unchanged starts the clone without
    /// reading the file for its digest (ADR a9w2). A world that is not a clone has no use for it.
    pub checked: Option<Checked>,
    /// The seed of a deterministic run, when the world is one: its threads take turns in a fixed
    /// order, its clocks count the run's own time from a fixed date, its random bytes come from
    /// the seed, and the processor's features, the CPUs and the memory it is told of are fixed
    /// values, so the same world gives the same output every time (ADR h5d2).
    pub deterministic: Option<u64>,
    /// The boundary port that decides every crossing of the world (ADR nz4h). The default
    /// refuses every crossing.
    pub boundary: boundary::Port,
    /// How the world's threads stand against other work on the machine (ADR 77cj): a clone that
    /// speculates runs at [`Priority::Background`], so the caller's real work keeps its speed.
    pub priority: Priority,
}

/// How a world's threads stand against other work on the machine when both want a processor
/// (ADR 77cj). Every thread the world runs on takes it for the run, and the caller's thread has
/// its own back after.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Priority {
    /// As the caller's own work: the world's threads take the class of the thread that runs it.
    #[default]
    Normal,
    /// Work the caller waits for, but not at once: below the caller's own work, never above it.
    Utility,
    /// Work no one waits for, such as a speculative clone: it runs on what the machine has spare.
    /// On macOS on Apple silicon its threads run on the efficiency cores alone.
    Background,
}

impl World {
    /// A world that runs the program at `path` of its image (ADR hf8d), with no zone and no
    /// arguments: give it an image with [`World::image`].
    pub fn at(path: impl Into<Vec<u8>>) -> World {
        World {
            program_at: Some(path.into()),
            ..World::new(Vec::new())
        }
    }

    /// A world that runs `program` with no zone and no arguments.
    pub fn new(program: Vec<u8>) -> World {
        World {
            program,
            program_at: None,
            args: Vec::new(),
            image: None,
            base: None,
            shared: Vec::new(),
            layer: None,
            resume_layer: false,
            cancel: None,
            input: Vec::new(),
            env: Vec::new(),
            dir: None,
            read_only: Vec::new(),
            memory: None,
            cpus: None,
            streams: None,
            signals: None,
            clone_of: None,
            checked: None,
            deterministic: None,
            boundary: boundary::Port::default(),
            priority: Priority::Normal,
        }
    }

    /// A clone: a world that goes on from the snapshot at `snapshot`, where its program waited
    /// for its standard input. Its first read is answered with this world's [`World::input`].
    /// Give it the snapshot's image with [`World::image`]. For a snapshot made with
    /// [`World::layer`], give each clone a new layer path for its own copy of those writes.
    pub fn clone_of(snapshot: impl AsRef<Path>) -> World {
        World {
            clone_of: Some(snapshot.as_ref().to_path_buf()),
            ..World::new(Vec::new())
        }
    }

    /// Gives the world the boundary port `port`, which decides each of its crossings (ADR nz4h).
    pub fn boundary(mut self, port: impl boundary::Boundary + 'static) -> World {
        self.boundary = boundary::Port::new(port);
        self
    }

    /// Says the clone's snapshot was checked or written as `checked`, as the field of that name
    /// says: a new platform starts the clone without reading the whole file, while the file is
    /// unchanged.
    pub fn checked(mut self, checked: Checked) -> World {
        self.checked = Some(checked);
        self
    }

    /// Runs the world's threads at `priority`, as the field of that name says. A clone takes it
    /// too.
    pub fn priority(mut self, priority: Priority) -> World {
        self.priority = priority;
        self
    }

    /// Makes the run deterministic, with random bytes from `seed`, as the field of that name says.
    /// Its random bytes are not secret: anyone with the seed has them.
    pub fn deterministic(mut self, seed: u64) -> World {
        self.deterministic = Some(seed);
        self
    }

    /// Gives the program `bytes` as its standard input, then the end of it.
    pub fn input(mut self, bytes: Vec<u8>) -> World {
        self.input = bytes;
        self
    }

    /// Lets `cancel` end the run: once it is cancelled, before or during the run, the run ends
    /// with [`Error::Cancelled`] and leaves no layer file.
    pub fn cancelled_by(mut self, cancel: &Cancel) -> World {
        self.cancel = Some(cancel.clone());
        self
    }

    /// Has the run write its changes to a new carboy layer file at `path`, over the image.
    pub fn layer(mut self, path: impl AsRef<Path>) -> World {
        self.layer = Some(path.as_ref().to_path_buf());
        self.resume_layer = false;
        self
    }

    /// Has the run go on from the layer file at `path`, which an earlier run wrote over the same
    /// image: the world sees the image under that run's changes and adds its own to the same file.
    /// A file that is not there, or is not a whole layer over this image, is refused before the
    /// run with [`Error::LayerRefused`]; a run that fails leaves the file as it was.
    pub fn resume_layer(mut self, path: impl AsRef<Path>) -> World {
        self.layer = Some(path.as_ref().to_path_buf());
        self.resume_layer = true;
        self
    }

    /// Gives the world the carboy image at `path` as its root.
    pub fn image(mut self, path: impl AsRef<Path>) -> World {
        self.image = Some(path.as_ref().to_path_buf());
        self
    }

    /// Gives the image its base at `path`, the image it keeps its unchanged files' data in (ADR
    /// kpw8). An image that names no base reads as it is. An image that names one and is given
    /// none, or another, is refused before the run with [`Error::ImageBaseMismatch`].
    pub fn base(mut self, path: impl AsRef<Path>) -> World {
        self.base = Some(path.as_ref().to_path_buf());
        self
    }

    /// Gives the image the shared image at `path`, the next of those it names, in its order (ADR
    /// kpw8). An image that names more, or fewer, or others, is refused before the run with
    /// [`Error::ImageSharedMismatch`].
    pub fn shared(mut self, path: impl AsRef<Path>) -> World {
        self.shared.push(path.as_ref().to_path_buf());
        self
    }

    /// Gives the program its arguments.
    pub fn args(mut self, args: Vec<Vec<u8>>) -> World {
        self.args = args;
        self
    }

    /// Gives the first program its environment, each entry `NAME=value`.
    pub fn env(mut self, env: Vec<Vec<u8>>) -> World {
        self.env = env;
        self
    }

    /// Starts the first program in the image's folder `path`, an absolute path.
    pub fn dir(mut self, path: impl Into<Vec<u8>>) -> World {
        self.dir = Some(path.into());
        self
    }

    /// Sets the most memory the world may use, in bytes (ADR 2qux).
    pub fn memory(mut self, bytes: u64) -> World {
        self.memory = Some(bytes);
        self
    }

    /// Sets the most processors the world is told of (ADR 2qux).
    pub fn cpus(mut self, cpus: core::num::NonZeroU32) -> World {
        self.cpus = Some(cpus);
        self
    }

    /// Makes the image's paths `paths`, and what is under them, take no write (ADR rncn).
    pub fn read_only(mut self, paths: Vec<Vec<u8>>) -> World {
        self.read_only = paths;
        self
    }

    /// Gives descriptors 0 to 2 the caller's streams: what the program writes to 1 and 2 reaches
    /// them as it writes it, and nothing is kept in [`Outcome::output`].
    pub fn streams(mut self, streams: Streams) -> World {
        self.streams = Some(streams);
        self
    }

    /// Has `signaller` send signals into the world while it runs (ADR hku3).
    pub fn signalled_by(mut self, signaller: &Signaller) -> World {
        self.signals = Some(signaller.clone());
        self
    }
}

/// A handle that ends a run from outside it, such as on Ctrl-C or at a time limit.
///
/// Clones share one state. It is cancelled once and stays cancelled. A platform watches it while a
/// world runs: a cancel ends the world as a fault would, and the run gives
/// [`Error::Cancelled`]. `cancel` takes a lock, so it is not for a signal handler: the handler
/// wakes a thread, and that thread cancels. A watcher must not call the handle it watches.
#[derive(Clone, Default)]
pub struct Cancel {
    inner: Arc<CancelState>,
}

/// The watchers of a [`Cancel`], each with the number its [`Watch`] removes it by.
type Watchers = Vec<(u64, Box<dyn Fn() + Send>)>;

#[derive(Default)]
struct CancelState {
    cancelled: AtomicBool,
    next: AtomicU64,
    watchers: Mutex<Watchers>,
}

impl Cancel {
    /// A handle that is not cancelled.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Cancels: every watcher is called once, now. A second cancel does nothing.
    pub fn cancel(&self) {
        let watchers = self.watchers();
        if !self.inner.cancelled.swap(true, Ordering::AcqRel) {
            for (_, watcher) in watchers.iter() {
                watcher();
            }
        }
    }

    /// Whether it was cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Calls `on_cancel` when it is cancelled, or now if it already was, until the returned
    /// [`Watch`] is dropped. For a platform, around the part of a run that a cancel must end.
    pub fn watch(&self, on_cancel: impl Fn() + Send + 'static) -> Watch<'_> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let mut watchers = self.watchers();
        // Under the lock: a cancel either sees this watcher, or has already set the flag.
        if self.is_cancelled() {
            on_cancel();
        }
        watchers.push((id, Box::new(on_cancel)));
        Watch { cancel: self, id }
    }

    fn watchers(&self) -> std::sync::MutexGuard<'_, Watchers> {
        self.inner
            .watchers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }
}

impl fmt::Debug for Cancel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Cancel")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// Two handles are equal when they are clones of one.
impl PartialEq for Cancel {
    fn eq(&self, other: &Cancel) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for Cancel {}

/// A watcher of a [`Cancel`]: it is no longer called once this is dropped.
pub struct Watch<'c> {
    cancel: &'c Cancel,
    id: u64,
}

impl Drop for Watch<'_> {
    fn drop(&mut self) {
        self.cancel.watchers().retain(|(id, _)| *id != self.id);
    }
}

/// What the read set of a run holds, as counts (the set itself stays with the platform).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReadSummary {
    /// Entries the run read, looked up, listed or stat-ed.
    pub entries: u64,
    /// Lookups that found nothing, including repeats and misses after overflow.
    pub misses: u64,
    /// Whether the set could not hold everything the run did: it is then not a complete record.
    pub incomplete: bool,
}

/// What a run gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// The status the program ended with (`exit_group`'s argument).
    pub status: i32,
    /// Everything the program wrote to descriptors 1 and 2.
    pub output: Vec<u8>,
    /// Calls the sentry forwarded to the host, and so exits from the guest.
    pub exits: u64,
    /// What the run read from its image.
    pub reads: ReadSummary,
    /// Ticks of the guest's generic counter from its first instruction to `exit_group`. A clone
    /// counts from its snapshot's world's first instruction.
    pub elapsed_ticks: u64,
    /// The counter's frequency, in ticks per second.
    pub frequency_hz: u64,
    /// The spills of the layer to its file during the run: 0 without a layer.
    pub spills: u64,
    /// The bytes those spills wrote to the layer's file.
    pub spilled_bytes: u64,
    /// The most memory the world held at once, in bytes: the pool's blocks of 2 MiB in use or
    /// kept warm, from the blocks its program was loaded in (ADR z6eg). The world's own, apart
    /// from the platform's and the process's; whole blocks bound it, so a block whose pages the
    /// world did not all touch counts whole. A clone counts from its snapshot's world's.
    pub peak_memory: u64,
    /// What the sentry counted, when the build keeps its counts (`counts` feature);
    /// `None` otherwise.
    pub counts: Option<Counts>,
}

/// The sentry's counts of one run, in the order of the table that names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counts {
    /// Each count.
    pub counters: Vec<Count>,
}

/// One count of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    /// Its name, as the table names it.
    pub name: &'static str,
    /// Its unit: `count`, `ticks`, `bytes` or `blocks`.
    pub unit: &'static str,
    /// Its value at the run's end.
    pub value: u64,
}

/// A world kept where its program waited for its standard input, in a file that clones start
/// from ([`Platform::snapshot`], [`World::clone_of`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The file it is kept in.
    pub path: PathBuf,
    /// The SHA-256 of the file's contents, which a platform checks before a first clone.
    pub digest: [u8; 32],
    /// The file as it was written, for [`World::checked`]: clones given it in other platforms
    /// skip the digest check while the file is unchanged.
    pub checked: Checked,
    /// The bytes of the world's memory it keeps.
    pub memory: u64,
    /// What the program wrote to descriptors 1 and 2 before it waited.
    pub output: Vec<u8>,
}

/// Intended platform operation for the shared preflight.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    /// Start a fresh world or resume a clone.
    Run,
    /// Capture at input. A ring responder cannot be captured.
    Snapshot {
        /// Whether the platform's ring responder is on.
        ring: bool,
    },
}

/// Common refusals before dispatch. The adapter must still verify opened
/// files and create fresh layers exclusively. Paths can change after this.
pub fn preflight(world: &World, operation: Operation) -> Result<(), Error> {
    if let Operation::Snapshot { ring } = operation {
        if world.clone_of.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "a clone is not kept again",
            });
        }
        if world.resume_layer {
            return Err(Error::SnapshotRefused {
                reason: "a snapshot cannot resume an existing layer",
            });
        }
        if world.streams.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "a world with streams of its caller",
            });
        }
        if ring {
            return Err(Error::SnapshotRefused {
                reason: "the ring is on",
            });
        }
        if world.deterministic.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "a deterministic world",
            });
        }
    }
    if world.cancel.as_ref().is_some_and(Cancel::is_cancelled) {
        return Err(Error::Cancelled);
    }
    if let Some(snapshot) = &world.clone_of {
        if world.resume_layer {
            return Err(Error::SnapshotRefused {
                reason: "a clone cannot resume an existing layer",
            });
        }
        if world.streams.is_some()
            || !world.env.is_empty()
            || world.dir.is_some()
            || world.program_at.is_some()
            || world.memory.is_some()
            || world.cpus.is_some()
        {
            return Err(Error::SnapshotRefused {
                reason: "a clone goes on with its snapshot's program, streams, environment, folder, memory and processors",
            });
        }
        if world.deterministic.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "a deterministic clone",
            });
        }
        if !snapshot.is_file() {
            return Err(Error::SnapshotUnreadable {
                path: snapshot.clone(),
            });
        }
    }
    let image = world
        .image
        .as_ref()
        .ok_or(Error::Host { call: "no image" })?;
    if !image.is_file() {
        return Err(Error::ImageUnreadable {
            path: image.clone(),
        });
    }
    if let Some(layer) = world.layer.as_ref()
        && !world.resume_layer
        && layer.symlink_metadata().is_ok()
    {
        return Err(Error::LayerExists {
            path: layer.clone(),
        });
    }
    Ok(())
}

/// A platform: a hypervisor, or a fake in tests. It runs a world in a kept VM when it can.
pub trait Platform {
    /// Runs `world` until its program ends, and returns what it did. A world made with
    /// [`World::clone_of`] goes on from its snapshot.
    fn run(&mut self, world: &World) -> Result<Outcome, Error>;

    /// Runs `world` until its program reads standard input with none of the world's input left,
    /// and keeps the world as it is at that read in a new file at `path`: a clone of the running
    /// world. The world ends there. A world whose program ends first is
    /// [`Error::NotPaused`]; one that cannot be kept at that point is
    /// [`Error::SnapshotRefused`].
    fn snapshot(&mut self, world: &World, path: &Path) -> Result<Snapshot, Error>;
}

/// What a run can fail with. Matched by variant, never by text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The image is not a carboy image, or is damaged. Refused before anything is mapped.
    ImageDamaged {
        /// The file that was refused.
        path: PathBuf,
        /// What failed, as carboy names it.
        reason: String,
    },
    /// The image keeps its unchanged files' data in a base, and none was given, or the one given
    /// is not the base it names (ADR kpw8). Refused before anything is mapped.
    ImageBaseMismatch {
        /// The image that was refused.
        path: PathBuf,
    },
    /// The image keeps files' data in shared images, and they were not all given, in its order, or
    /// one given is not the one it names, or more were given than it names (ADR kpw8). Refused
    /// before anything is mapped.
    ImageSharedMismatch {
        /// The image that was refused.
        path: PathBuf,
    },
    /// The image, with its base and its shared images, is larger than the guest's address space for an image, 16 GiB.
    ImageTooLarge {
        /// Its length in bytes.
        len: u64,
    },
    /// The image could not be read.
    ImageUnreadable {
        /// The file.
        path: PathBuf,
    },
    /// The layer's file could not be made or written. A run that fails leaves no
    /// layer file.
    LayerUnwritable {
        /// The file.
        path: PathBuf,
    },
    /// The layer's file is already there: a run makes its layer and never replaces a file.
    LayerExists {
        /// The file.
        path: PathBuf,
    },
    /// The earlier layer a world was to go on from is not there, or is not a whole layer over the
    /// world's image ([`World::resume_layer`]). Nothing ran, and the file is as it was.
    LayerRefused {
        /// The file.
        path: PathBuf,
    },
    /// The program file could not be read.
    ProgramUnreadable {
        /// The file.
        path: PathBuf,
    },
    /// The program is not an aarch64 Linux executable that belljar loads: a static one, a
    /// position-independent one, or one with an interpreter.
    NotAarch64Program {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The program names an interpreter that the image does not hold, or no image is given.
    InterpreterNotFound {
        /// The interpreter's path, as the program names it.
        path: String,
    },
    /// The world's program, named by its path ([`World::at`]), is no program of the image: no
    /// such file, not a file, not executable, or a chain of `#!` scripts longer than Linux allows.
    ProgramNotFound {
        /// The path, as the world or a script names it.
        path: String,
    },
    /// A segment of the program falls outside the memory the platform gives it.
    SegmentOutside,
    /// The world's working folder is not a folder of the image.
    FolderNotFound {
        /// The path, as the world gives it.
        path: String,
    },
    /// The world needed more memory than it may use: its [`World::memory`], or the machine's.
    OutOfMemory {
        /// The memory it may use, in bytes.
        limit: u64,
    },
    /// A path of [`World::read_only`] is not absolute or holds `.` or `..`, or the paths are
    /// longer than the sentry's area for them.
    ReadOnlyPathRefused {
        /// The path, as the world gives it, or empty when the list is too long.
        path: String,
    },
    /// A standard stream the caller gave could not be used: its descriptor could not be copied,
    /// or it is a kind belljar cannot read or write.
    StreamUnusable {
        /// The descriptor it was for, 0 to 2.
        stream: u8,
    },
    /// The program made a system call that no part of belljar answers.
    UnknownCall {
        /// The Linux system call number.
        nr: u64,
    },
    /// The guest took an exception the sentry does not handle.
    GuestFault {
        /// The exception syndrome.
        syndrome: u64,
        /// The faulting address.
        far: u64,
    },
    /// The platform's hypervisor refused a call.
    Hypervisor {
        /// The function that refused.
        call: &'static str,
        /// Its return code.
        code: i32,
    },
    /// The world's [`Cancel`] was cancelled, and the run ended before its program did. It leaves
    /// no layer file.
    Cancelled,
    /// No platform on this system runs worlds.
    NoPlatform,
    /// The program ended before it read its standard input, so there is no point to keep:
    /// a snapshot needs a program that waits for input.
    NotPaused {
        /// The status it ended with.
        status: i32,
    },
    /// The world cannot be kept where it waited, for example when a sibling is
    /// executing outside a guest wait or sleep, or a layer was resumed. Nothing is written.
    SnapshotRefused {
        /// What stops it.
        reason: &'static str,
    },
    /// The snapshot's file could not be written. Nothing is left at its path.
    SnapshotUnwritable {
        /// The file.
        path: PathBuf,
    },
    /// The snapshot's file could not be read.
    SnapshotUnreadable {
        /// The file.
        path: PathBuf,
    },
    /// The file is not a snapshot of this platform, or is damaged. Refused before
    /// anything is mapped.
    SnapshotDamaged {
        /// The file.
        path: PathBuf,
        /// What failed.
        reason: String,
    },
    /// The clone does not match its snapshot: another image, or a machine that tells programs
    /// of other processor features or gives a smaller pool.
    SnapshotMismatch {
        /// What differs.
        what: &'static str,
    },
    /// The snapshot was made by another build of the platform: another sentry, or a state of
    /// another version. Refused before anything is mapped; the caller makes the snapshot again.
    SnapshotOutdated {
        /// What differs.
        what: &'static str,
    },
    /// The host failed in a way the caller did not cause (memory, a file).
    Host {
        /// What the host was doing.
        call: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::ImageDamaged { path, reason } => {
                write!(f, "the image {} is damaged: {reason}", path.display())
            }
            Error::ImageBaseMismatch { path } => write!(
                f,
                "the image {} keeps its data in a base that was not given, or is another",
                path.display()
            ),
            Error::ImageSharedMismatch { path } => write!(
                f,
                "the image {} keeps data in shared images that were not given in its order, or are others",
                path.display()
            ),
            Error::ImageTooLarge { len } => write!(
                f,
                "the image is {len} bytes, more than the 16 GiB a world maps"
            ),
            Error::ImageUnreadable { path } => {
                write!(f, "cannot read the image {}", path.display())
            }
            Error::LayerUnwritable { path } => {
                write!(f, "cannot write the layer {}", path.display())
            }
            Error::LayerRefused { path } => {
                write!(
                    f,
                    "the layer {} is not a layer over this image to go on from",
                    path.display()
                )
            }
            Error::LayerExists { path } => {
                write!(f, "the layer {} already exists", path.display())
            }
            Error::ProgramUnreadable { path } => {
                write!(f, "cannot read the program {}", path.display())
            }
            Error::NotAarch64Program { reason } => {
                write!(
                    f,
                    "the program is not an aarch64 Linux executable: {reason}"
                )
            }
            Error::ProgramNotFound { path } => write!(
                f,
                "no program to run at {path} in the image: no such file, not a file, not executable, or a chain of scripts too long"
            ),
            Error::InterpreterNotFound { path } => {
                write!(f, "the program's interpreter {path} is not in the image")
            }
            Error::FolderNotFound { path } => {
                write!(f, "the working folder {path} is not a folder of the image")
            }
            Error::OutOfMemory { limit } => {
                write!(
                    f,
                    "the world needed more than its {} MiB of memory",
                    limit >> 20
                )
            }
            Error::ReadOnlyPathRefused { path } if path.is_empty() => {
                write!(f, "the read-only paths are too long for the world")
            }
            Error::ReadOnlyPathRefused { path } => {
                write!(f, "the read-only path {path} is not an absolute path")
            }
            Error::StreamUnusable { stream } => {
                write!(f, "the stream given for descriptor {stream} cannot be used")
            }
            Error::SegmentOutside => {
                write!(f, "a segment of the program does not fit in its memory")
            }
            Error::UnknownCall { nr } => write!(
                f,
                "the program made system call {nr}, which belljar does not answer"
            ),
            Error::GuestFault { syndrome, far } => {
                write!(
                    f,
                    "the guest faulted (syndrome {syndrome:#x}, address {far:#x})"
                )
            }
            Error::Hypervisor { call, code } => write!(f, "{call} failed with {code}"),
            Error::Cancelled => write!(f, "the run was cancelled"),
            Error::NoPlatform => write!(f, "no platform on this system runs worlds"),
            Error::NotPaused { status } => write!(
                f,
                "the program ended with status {status} before it read its standard input"
            ),
            Error::SnapshotRefused { reason } => {
                write!(f, "the world cannot be kept where it waited: {reason}")
            }
            Error::SnapshotUnwritable { path } => {
                write!(f, "cannot write the snapshot {}", path.display())
            }
            Error::SnapshotUnreadable { path } => {
                write!(f, "cannot read the snapshot {}", path.display())
            }
            Error::SnapshotDamaged { path, reason } => {
                write!(f, "the snapshot {} is damaged: {reason}", path.display())
            }
            Error::SnapshotMismatch { what } => {
                write!(f, "the clone does not match its snapshot: {what}")
            }
            Error::SnapshotOutdated { what } => {
                write!(f, "the snapshot was made by another build: {what}")
            }
            Error::Host { call } => write!(f, "the host failed in {call}"),
        }
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn a_cancel_calls_each_watcher_once_and_a_watcher_after_it_at_once() {
        let cancel = Cancel::new();
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let watch = cancel.watch(move || {
            c.fetch_add(1, Ordering::SeqCst);
        });
        assert!(!cancel.is_cancelled());
        cancel.clone().cancel();
        cancel.cancel();
        assert!(cancel.is_cancelled());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "a second cancel does nothing"
        );
        drop(watch);
        let c = calls.clone();
        let _late = cancel.watch(move || {
            c.fetch_add(10, Ordering::SeqCst);
        });
        assert_eq!(
            calls.load(Ordering::SeqCst),
            11,
            "a watcher of a cancelled handle is called now"
        );
    }

    #[test]
    fn a_dropped_watch_is_not_called() {
        let cancel = Cancel::new();
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        drop(cancel.watch(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        cancel.cancel();
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_world_keeps_its_cancel_and_clones_are_equal() {
        let cancel = Cancel::new();
        let world = World::new(Vec::new()).cancelled_by(&cancel);
        assert_eq!(world.cancel.as_ref(), Some(&cancel));
        assert_ne!(world.cancel.as_ref(), Some(&Cancel::new()));
        cancel.cancel();
        assert!(world.cancel.as_ref().is_some_and(Cancel::is_cancelled));
    }
}
