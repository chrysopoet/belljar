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
}

impl World {
    /// A world that runs `program` with no zone and no arguments.
    pub fn new(program: Vec<u8>) -> World {
        World {
            program,
            args: Vec::new(),
            image: None,
            layer: None,
        }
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
    /// The image is larger than the guest's address space for an image, 1 GiB.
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
                "the image is {len} bytes, more than the 1 GiB a world maps"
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
            Error::NoPlatform => write!(f, "no platform on this system runs worlds"),
            Error::Host { call } => write!(f, "the host failed in {call}"),
        }
    }
}

impl std::error::Error for Error {}
