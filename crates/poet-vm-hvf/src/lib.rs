//! poet-vm's platform on Hypervisor.framework (macOS, Apple silicon).
//!
//! A world is a kept VM's run: the sentry (`poet-vm-sentry`, built by `build.rs`) answers the
//! program's system calls at the guest's EL1, the image is mapped read-only from its file, and
//! the program's memory is a fresh region. The layout and the ELF loader are platform-neutral
//! and tested on every system; the run is macOS on Apple silicon only.
//!
//! # Start here
//!
//! ```no_run
//! use poet_vm::{Platform, World};
//!
//! # fn demo(program: Vec<u8>) -> Result<(), poet_vm::Error> {
//! let mut platform = poet_vm_hvf::HvfPlatform::new()?;
//! let outcome = platform.run(&World::new(program).image("project.img"))?;
//! assert_eq!(outcome.status, 0);
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

pub mod batch;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod call;
pub mod crew;
pub mod elf;
pub mod layout;
pub mod readahead;
pub mod sample;
pub mod snapshot;
pub mod spares;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod waits;

/// The sentry's link map, as `ld.lld` wrote it when it linked the sentry this crate runs: each
/// function's address and size, for naming the program counters of a [`sample::Profile`]
///. Empty on systems without Hypervisor.framework, where no sentry is built.
pub const SENTRY_MAP: &str = include_str!(concat!(env!("OUT_DIR"), "/sentry.map"));

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod footprint;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod links;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod journal;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use journal::BoundaryLog;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod qos;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod ring;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod termios;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use mac::{HvfPlatform, WARM_RESERVE};
/// The processor features a world tells its programs of.
pub use poet_vm_linux::caps::Caps;
/// The names and units of the sentry's counts, which a counts build reports.
pub use poet_vm_linux::counts::COUNTERS as COUNT_NAMES;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub use ring::{Guest, Responder, Stats};

/// The platform on systems without Hypervisor.framework: it runs no world.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
pub struct HvfPlatform;

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
impl HvfPlatform {
    /// Gives the platform. Always fails here: the platform needs macOS on Apple silicon.
    pub fn new() -> Result<HvfPlatform, poet_vm::Error> {
        Err(poet_vm::Error::NoPlatform)
    }

    /// Matches the supported platform's opt-in build setting.
    pub fn with_compact_build(self) -> Self {
        self
    }

    /// Scoped reads require the native platform.
    pub fn read_step(
        &mut self,
        _world: &poet_vm::World,
        _path: &[u8],
    ) -> Result<poet_vm::Outcome, poet_vm::Error> {
        Err(poet_vm::Error::NoPlatform)
    }

    /// Waiting clones require the native platform.
    pub fn run_waiting_clone(
        &mut self,
        _world: &poet_vm::World,
        _receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<poet_vm::Outcome, poet_vm::Error> {
        Err(poet_vm::Error::NoPlatform)
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
impl poet_vm::Platform for HvfPlatform {
    fn run(&mut self, _world: &poet_vm::World) -> Result<poet_vm::Outcome, poet_vm::Error> {
        Err(poet_vm::Error::NoPlatform)
    }

    fn snapshot(
        &mut self,
        _world: &poet_vm::World,
        _path: &std::path::Path,
    ) -> Result<poet_vm::Snapshot, poet_vm::Error> {
        Err(poet_vm::Error::NoPlatform)
    }
}
