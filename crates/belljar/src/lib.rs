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

#![warn(missing_docs)]

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// A world: the program to run and the zones it may read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// The program, an aarch64 Linux executable: static, or with an interpreter in the image
    /// (ADR 0027).
    pub program: Vec<u8>,
    /// Its arguments, the first being its name.
    pub args: Vec<Vec<u8>>,
    /// The sealed read zone: a carboy image. The program sees it as its root.
    pub image: Option<PathBuf>,
    /// The layer the run writes, over the image: a carboy layer file made new at this path
    /// (ADR 0023). Without one, the world is read-only and every write is `EROFS`.
    pub layer: Option<PathBuf>,
    /// What ends the run from outside it (ADR 0056): once cancelled, the run ends with
    /// [`Error::Cancelled`] and leaves no layer file.
    pub cancel: Option<Cancel>,
}

impl World {
    /// A world that runs `program` with no zone and no arguments.
    pub fn new(program: Vec<u8>) -> World {
        World {
            program,
            args: Vec::new(),
            image: None,
            layer: None,
            cancel: None,
        }
    }

    /// Lets `cancel` end the run: once it is cancelled, before or during the run, the run ends
    /// with [`Error::Cancelled`] and leaves no layer file (ADR 0056).
    pub fn cancelled_by(mut self, cancel: &Cancel) -> World {
        self.cancel = Some(cancel.clone());
        self
    }

    /// Has the run write its changes to a new carboy layer file at `path`, over the image.
    pub fn layer(mut self, path: impl AsRef<Path>) -> World {
        self.layer = Some(path.as_ref().to_path_buf());
        self
    }

    /// Gives the world the carboy image at `path` as its root.
    pub fn image(mut self, path: impl AsRef<Path>) -> World {
        self.image = Some(path.as_ref().to_path_buf());
        self
    }

    /// Gives the program its arguments.
    pub fn args(mut self, args: Vec<Vec<u8>>) -> World {
        self.args = args;
        self
    }
}

/// A handle that ends a run from outside it, such as on Ctrl-C or at a time limit (ADR 0056).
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
    /// Lookups that found nothing.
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
    /// Ticks of the guest's generic counter from its first instruction to `exit_group`.
    pub elapsed_ticks: u64,
    /// The counter's frequency, in ticks per second.
    pub frequency_hz: u64,
    /// The spills of the layer to its file during the run: 0 without a layer (ADR 0023).
    pub spills: u64,
    /// The bytes those spills wrote to the layer's file.
    pub spilled_bytes: u64,
    /// What the sentry counted, when the build keeps its counts (`profile` feature, ADR 0075);
    /// `None` otherwise.
    pub profile: Option<Profile>,
}

/// The sentry's counts of one run, in the order of the table that names them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Each count.
    pub counters: Vec<ProfileCounter>,
}

/// One count of a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileCounter {
    /// Its name, as the table names it.
    pub name: &'static str,
    /// Its unit: `count`, `ticks`, `bytes` or `blocks`.
    pub unit: &'static str,
    /// Its value at the run's end.
    pub value: u64,
}

/// A platform: a hypervisor, or a fake in tests. It runs a world in a kept VM when it can.
pub trait Platform {
    /// Runs `world` until its program ends, and returns what it did.
    fn run(&mut self, world: &World) -> Result<Outcome, Error>;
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
    /// The image is larger than the guest's address space for an image, 16 GiB (ADR 0059).
    ImageTooLarge {
        /// Its length in bytes.
        len: u64,
    },
    /// The image could not be read.
    ImageUnreadable {
        /// The file.
        path: PathBuf,
    },
    /// The layer's file could not be made or written (ADR 0023). A run that fails leaves no
    /// layer file.
    LayerUnwritable {
        /// The file.
        path: PathBuf,
    },
    /// The layer's file is already there: a run makes its layer and never replaces a file (ADR 0054).
    LayerExists {
        /// The file.
        path: PathBuf,
    },
    /// The program file could not be read.
    ProgramUnreadable {
        /// The file.
        path: PathBuf,
    },
    /// The program is not an aarch64 Linux executable that belljar loads: a static one, a
    /// position-independent one, or one with an interpreter (ADR 0027).
    NotAarch64Program {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The program names an interpreter that the image does not hold, or no image is given
    /// (ADR 0027).
    InterpreterNotFound {
        /// The interpreter's path, as the program names it.
        path: String,
    },
    /// A segment of the program falls outside the memory the platform gives it.
    SegmentOutside,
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
    /// no layer file (ADR 0056).
    Cancelled,
    /// No platform on this system runs worlds.
    NoPlatform,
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
            Error::InterpreterNotFound { path } => {
                write!(f, "the program's interpreter {path} is not in the image")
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
