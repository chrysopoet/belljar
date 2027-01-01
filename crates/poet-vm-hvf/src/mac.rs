//! The platform on Hypervisor.framework: one VM per process, kept for the platform's life, and
//! one world per run. A run maps the sentry and the program in a fresh region, maps the image
//! read-only from its file, and steps the vCPU until the program ends.

mod ffi;
mod layer_host;
mod load;
mod region;
mod run;
mod vcpu;

#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Mutex;
use std::thread::JoinHandle;

use poet_vm::{Checked, Error, Outcome, Platform, Snapshot, World, boundary};
use poet_vm_linux::caps::{Caps, IdRegisters};

use self::ffi::{
    ExitInfo, ID_AA64ISAR0_EL1, ID_AA64ISAR1_EL1, ID_AA64MMFR1_EL1, ID_AA64PFR0_EL1, get_sys, hv,
    hv_vcpu_create, hv_vcpu_destroy, hv_vm_create, hv_vm_destroy,
};
use self::region::{ImagesKey, KeptImage, Region, SPARES, Vcpu, pool_len, unmap_region};
use self::run::Done;
use crate::layout;
use crate::spares::Spares;
use crate::waits::{Report, Trace};

pub use self::ffi::WARM_RESERVE;
pub(crate) use self::ffi::remap_span;

/// The poet-vm platform on Hypervisor.framework. One per process: the framework allows one VM.
pub struct HvfPlatform {
    vcpu: u64,
    exit: *const ExitInfo,
    /// SCTLR_EL1 for every world, chosen once from the features the vCPU reports.
    sctlr: u64,
    /// The processor features every world tells its programs of, from the vCPU's ID registers.
    caps: Caps,
    /// The free memory a world keeps mapped, in bytes (see [`WARM_RESERVE`]).
    warm_reserve: u64,
    compact_build: bool,
    scoped_read: Option<Vec<u8>>,
    journal: Option<Mutex<crate::journal::Journal>>,
    /// The images this platform has checked, by identity. A world whose
    /// image is listed here maps it without checking it again.
    checked: Vec<ImagesKey>,
    /// The image the VM maps now, kept while the next world uses the same one.
    image: Option<KeptImage>,
    /// The snapshots this platform has checked by their digest or written, by identity: a clone
    /// of one listed here opens it by its layout alone.
    snapshots: Vec<Checked>,
    /// The region the VM maps at `REGION_BASE` and `POOL_BASE`, zeroed and kept between worlds.
    /// `None` while a world runs or after a clear failed, and the next world maps a new one.
    region: Option<Region>,
    /// The size of a world's pool.
    pool_len: u64,
    /// Whether a boundary call remaps the pages it read. On by default; a measurement
    /// turns it off as its control.
    remap: bool,
    /// The ring for the sentry's writes to descriptors 1 and 2. Off by default.
    ring: bool,
    /// What the last world's responder did, if the ring was on.
    last_ring: Option<crate::ring::Stats>,
    waits: Option<Trace>,
    /// Called with the process's footprint at each step of a boundary write: `before-read`,
    /// `read` (after the copy, before the remap) and `remapped`. A measurement's probe.
    probe: Option<fn(&'static str, u64)>,
    clone_probe: Option<fn(&'static str)>,
    prepare_clones: bool,
    quantum: Option<std::num::NonZeroU32>,
    /// The interval of the sampler, when a profile is asked for.
    sample_every: Option<std::time::Duration>,
    sample_callers: Option<std::ops::Range<u64>>,
    /// What the last world's sampler saw.
    last_profile: Option<crate::sample::Profile>,
    /// The thread that is zeroing the last world's region. The next world waits for it.
    clearing: Option<JoinHandle<Result<Region, Error>>>,
    /// The kept vCPUs that run the threads a program starts, across worlds. Dropped
    /// before the VM, which cannot be destroyed while a vCPU exists.
    spares: Option<Spares<Vcpu>>,
}

impl HvfPlatform {
    /// The processor features every world of this platform tells its programs of, in their
    /// `AT_HWCAP` and `AT_HWCAP2` and in `/proc/cpuinfo`: those of the vCPU that a program uses
    /// with no help from the kernel.
    pub fn caps(&self) -> Caps {
        self.caps
    }

    /// Creates the process's VM and its vCPU. Fails if another platform already holds the VM.
    pub fn new() -> Result<HvfPlatform, Error> {
        // SAFETY: the calls follow Hypervisor.framework's contract: one VM per process, and the
        // vCPU is used only on this thread, through this value.
        unsafe {
            hv("hv_vm_create", hv_vm_create(std::ptr::null_mut()))?;
            let mut vcpu = 0u64;
            let mut exit: *const ExitInfo = std::ptr::null();
            if let Err(e) = hv(
                "hv_vcpu_create",
                hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            ) {
                hv_vm_destroy();
                return Err(e);
            }
            let sctlr = layout::sctlr(get_sys(vcpu, ID_AA64MMFR1_EL1));
            let caps = Caps::from_ids(&IdRegisters {
                pfr0: get_sys(vcpu, ID_AA64PFR0_EL1),
                isar0: get_sys(vcpu, ID_AA64ISAR0_EL1),
                isar1: get_sys(vcpu, ID_AA64ISAR1_EL1),
            });
            Ok(HvfPlatform {
                vcpu,
                exit,
                sctlr,
                caps,
                warm_reserve: WARM_RESERVE,
                compact_build: false,
                scoped_read: None,
                journal: None,
                checked: Vec::new(),
                image: None,
                snapshots: Vec::new(),
                region: None,
                pool_len: pool_len(),
                remap: true,
                ring: false,
                last_ring: None,
                probe: None,
                clone_probe: None,
                prepare_clones: false,
                waits: None,
                sample_every: None,
                sample_callers: None,
                quantum: None,
                last_profile: None,
                clearing: None,
                spares: Some(Spares::new(SPARES, Vcpu::make, Vcpu::unmake)),
            })
        }
    }

    /// Record a fresh single-threaded read-only run with a caller-provided
    /// boundary. Real calls may have side effects even if recording fails.
    pub fn record_boundary(
        &mut self,
        world: &World,
    ) -> Result<(Outcome, crate::BoundaryLog), Error> {
        if !world.boundary.is_open() || world.deterministic.is_some() {
            return Err(Error::Host {
                call: "recording needs a live boundary",
            });
        }
        let (out, journal) = self.journal_run(world, crate::journal::Journal::default())?;
        Ok((out, journal.finish()?))
    }

    /// Replay socket calls from a private log. No caller port is invoked.
    /// Only the boundary is replayed. Compare the returned status and output
    /// separately when the program also depends on clocks or entropy.
    pub fn replay_boundary(
        &mut self,
        world: &World,
        log: &crate::BoundaryLog,
    ) -> Result<Outcome, Error> {
        let closed = world.clone().boundary(boundary::Closed);
        let (out, journal) = self.journal_run(&closed, log.replay())?;
        journal.finish()?;
        Ok(out)
    }

    fn journal_run(
        &mut self,
        world: &World,
        journal: crate::journal::Journal,
    ) -> Result<(Outcome, crate::journal::Journal), Error> {
        if self.ring
            || world.streams.is_some()
            || world.signals.is_some()
            || world.layer.is_some()
            || world.clone_of.is_some()
        {
            return Err(Error::Host {
                call: "unsupported boundary log scope",
            });
        }
        self.journal = Some(Mutex::new(journal));
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(world)));
        let saved = self.journal.take().expect("installed journal");
        let outcome = run.unwrap_or_else(|p| std::panic::resume_unwind(p))?;
        Ok((outcome, saved.into_inner().expect("the journal lock")))
    }

    /// Run a trusted static executable with one workspace read and captured output.
    /// The caller checks the executable against its launch grant. No time or
    /// randomness isolation is promised. Never retry a refusal unrestricted.
    pub fn read_step(&mut self, world: &World, path: &[u8]) -> Result<Outcome, Error> {
        if world.clone_of.is_some()
            || world.program_at.is_some()
            || world.layer.is_some()
            || world.streams.is_some()
            || world.signals.is_some()
            || world.boundary.is_open()
            || world.dir.is_some()
            || !world.input.is_empty()
            || !world.read_only.is_empty()
            || path.len() > poet_vm_linux::read_only::MAX - 2
            || !path.starts_with(b"/work/")
            || path.contains(&0)
            || path[1..]
                .split(|&b| b == b'/')
                .any(|p| p.is_empty() || p == b"." || p == b"..")
        {
            return Err(Error::Host {
                call: "unsupported read scope",
            });
        }
        self.scoped_read = Some(path.to_vec());
        let result = self.run(world);
        self.scoped_read = None;
        result
    }

    /// Run once with wait attribution. The caller still enforces the limit.
    pub fn observe_run(
        &mut self,
        world: &World,
        operation: u64,
        limit: std::time::Duration,
    ) -> (Result<Outcome, Error>, Report) {
        self.waits = Some(Trace::new());
        let result = self.run(world);
        (
            result,
            self.waits
                .take()
                .expect("active trace")
                .finish(operation, limit),
        )
    }

    /// Observe through snapshot creation, excluding time kept in storage.
    pub fn observe_snapshot(
        &mut self,
        world: &World,
        path: &Path,
        operation: u64,
        limit: std::time::Duration,
    ) -> (Result<Snapshot, Error>, Report) {
        self.waits = Some(Trace::new());
        let result = self.snapshot(world, path);
        (
            result,
            self.waits
                .take()
                .expect("active trace")
                .finish(operation, limit),
        )
    }

    /// Opt in for small builds on newly created layers only. Bound the layer to
    /// 8192 entries and extents, 1 MiB of paths and 256 MiB of data.
    /// Spill data above 4 MiB.
    /// Empty pool blocks are replaced immediately. Larger builds can exhaust
    /// the layer sooner. Resumed layers keep their existing capacity.
    pub fn with_compact_build(mut self) -> Self {
        self.compact_build = true;
        self
    }

    /// The same platform with another warm reserve, in bytes. For measurements and tests of the
    /// give-back: a world's default is [`WARM_RESERVE`].
    pub fn with_warm_reserve(mut self, bytes: u64) -> HvfPlatform {
        self.warm_reserve = bytes;
        self
    }

    /// The same platform with the remap after a boundary call on or off. Off is the
    /// control of a measurement: the host's second charge then stays.
    pub fn with_remap(mut self, on: bool) -> HvfPlatform {
        self.remap = on;
        self
    }

    /// The same platform with the ring for the sentry's writes on or off. On, a host
    /// thread answers the writes while a burst lasts; off, every write is an ordinary call.
    pub fn with_ring(mut self, on: bool) -> HvfPlatform {
        self.ring = on;
        self
    }

    /// What the last world's ring responder did, or `None` when the ring was off.
    pub fn last_ring_stats(&self) -> Option<crate::ring::Stats> {
        self.last_ring
    }

    /// Give deterministic worlds fixed user-instruction turns. Single stepping is slow.
    /// Other worlds and the default cooperative scheduler are unchanged.
    pub fn with_instruction_quantum(mut self, steps: std::num::NonZeroU32) -> Self {
        self.quantum = Some(steps);
        self
    }

    /// Restrict sentry samples to a leaf and report its caller's branch instruction.
    /// Use only with a leaf that preserves the link register.
    pub fn with_sample_callers(mut self, leaf: std::ops::Range<u64>) -> Self {
        self.sample_callers = Some(leaf);
        self
    }

    /// The same platform with a sampler: every `every`, each vCPU of a world that is in
    /// a run is stopped for a moment and its program counter recorded. For profiles only: each
    /// sample costs the world an exit.
    pub fn with_samples(mut self, every: std::time::Duration) -> HvfPlatform {
        self.sample_every = Some(every);
        self
    }

    /// What the last world's sampler saw, or `None` without [`HvfPlatform::with_samples`].
    pub fn last_profile(&self) -> Option<&crate::sample::Profile> {
        self.last_profile.as_ref()
    }

    /// The same platform with a footprint probe, called at `before-read`, `read` and `remapped`
    /// around each boundary write, at `before-spill` and `spilled` around each spill of
    /// a layer, and at `before-layer` and `layer-made` around making one. For
    /// measurements and tests only.
    pub fn with_footprint_probe(mut self, probe: fn(&'static str, u64)) -> HvfPlatform {
        self.probe = Some(probe);
        self
    }

    /// Marks clone phases for measurements. The marks follow
    /// validation and region acquisition, mapping, register and input restoration,
    /// and guest execution. The reader marks `enter` before its run loop and
    /// the first vCPU back marks `exit`. The `output` mark is on the first guest
    /// writer's thread, after copying bytes. A failed clone may stop early.
    pub fn with_clone_probe(mut self, probe: fn(&'static str)) -> HvfPlatform {
        self.clone_probe = Some(probe);
        self
    }

    /// Asks the host to read ahead the caller-supplied read-set byte ranges of `world`'s images
    /// through their file descriptors (`F_RDADVISE`), never through a mapping, so nothing is
    /// charged twice to the process's physical footprint. `HvfPlatform` retains no read set
    /// between runs.
    ///
    /// Pass ranges obtained from `poet_vm_image::ReadSet::ranges(&image)`. Returns the total
    /// number of advisory calls issued across the image, its base, and its shared images.
    pub fn read_ahead_image(
        &self,
        world: &World,
        ranges: &[(poet_vm_image::Holder, u64, u64)],
    ) -> Result<usize, Error> {
        let mut main_ranges = Vec::new();
        let mut base_ranges = Vec::new();
        let mut shared_ranges: Vec<Vec<(u64, u64)>> = vec![Vec::new(); world.shared.len()];
        for &(holder, off, len) in ranges {
            match holder {
                poet_vm_image::Holder::Image => main_ranges.push((off, len)),
                poet_vm_image::Holder::Base => base_ranges.push((off, len)),
                poet_vm_image::Holder::Shared(idx) => {
                    if let Some(slot) = shared_ranges.get_mut(usize::from(idx)) {
                        slot.push((off, len));
                    }
                }
            }
        }
        let mut calls = 0usize;
        if !main_ranges.is_empty()
            && let Some(path) = world.image.as_deref()
        {
            calls += crate::readahead::read_ahead_file(path, &main_ranges)?;
        }
        if !base_ranges.is_empty()
            && let Some(path) = world.base.as_deref()
        {
            calls += crate::readahead::read_ahead_file(path, &base_ranges)?;
        }
        for (path, spans) in world.shared.iter().zip(&shared_ranges) {
            if !spans.is_empty() {
                calls += crate::readahead::read_ahead_file(path, spans)?;
            }
        }
        Ok(calls)
    }

    /// Prepare clean private mappings after successful read-only clones. Use for
    /// repeated clones of a stable snapshot. Keep the file immutable for the
    /// lifetime of the platform. A different file or fresh world discards the
    /// preparation. Every call still checks the snapshot and image.
    pub fn with_prepared_clones(mut self) -> HvfPlatform {
        self.prepare_clones = true;
        self
    }
}

impl Drop for HvfPlatform {
    fn drop(&mut self) {
        // The kept vCPUs are destroyed first, each on its own thread.
        drop(self.spares.take());
        // A clear that is still running finishes first; its region is then unmapped from the VM
        // and dropped, before the VM is destroyed.
        let _ = self.wait_clear();
        if let Some(region) = self.region.take() {
            unmap_region(region.pool.len);
            drop(region);
        }
        // SAFETY: the vCPU and the VM were created by `new`, and no run is in progress.
        unsafe {
            hv_vcpu_destroy(self.vcpu);
            hv_vm_destroy();
        }
    }
}

impl Platform for HvfPlatform {
    fn run(&mut self, world: &World) -> Result<Outcome, Error> {
        poet_vm::preflight(world, poet_vm::Operation::Run)?;
        // The world's threads take its class from this one, which has its own back at the end.
        let _held = crate::qos::hold(world.priority)?;
        if let Some(path) = &world.clone_of {
            return self.run_clone(world, path, || Some(world.input.clone()));
        }
        match self.run_fresh(world, None)? {
            Done::Ended(outcome) => Ok(outcome),
            Done::Kept(_) => Err(Error::Host {
                call: "a snapshot nobody asked for",
            }),
        }
    }

    fn snapshot(&mut self, world: &World, path: &Path) -> Result<Snapshot, Error> {
        poet_vm::preflight(world, poet_vm::Operation::Snapshot { ring: self.ring })?;
        if world.layer.is_some()
            && (self.compact_build || path.exists() || world.layer.as_deref() == Some(path))
        {
            return Err(Error::SnapshotRefused {
                reason: "a layered snapshot needs a fresh path and a standard layer",
            });
        }
        let _held = crate::qos::hold(world.priority)?;
        match self.run_fresh(world, Some(path))? {
            Done::Kept(snapshot) => {
                // This platform wrote the file: its own clones need not read it again.
                self.mark_checked(snapshot.checked);
                Ok(snapshot)
            }
            Done::Ended(outcome) => Err(Error::NotPaused {
                status: outcome.status,
            }),
        }
    }
}
