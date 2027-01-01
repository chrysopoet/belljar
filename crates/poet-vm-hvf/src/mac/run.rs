//! World lifecycle execution: image verification, snapshots, clones, and fresh runs.

use std::fs::File;
use std::path::{Path, PathBuf};

use poet_vm::{Checked, Error, Outcome, Snapshot, World};
use poet_vm_layer::{ExtentFile, MappedImage};

use super::HvfPlatform;
use super::ffi::{
    BLOCK, CONTROL_BASE, CONTROL_BOUNDARY, CONTROL_CAPS, CONTROL_CPUS, CONTROL_DETERMINISTIC,
    CONTROL_EPOCH, CONTROL_MEMORY_OUT, CONTROL_SHARED, CONTROL_STREAMS, DET_CPUS, DET_EPOCH_NS,
    DET_RAM, Ends, HV_MEMORY_EXEC, HV_MEMORY_READ, Mode, Seeded, X0, hv, hv_vcpu_set_reg,
    hv_vm_map, hv_vm_unmap, mach_absolute_time, restore, round_up, sentry_digest, world_cpus,
};
use super::layer_host::{
    Keep, LAYER_DATA, LAYER_PATHS, LayerHost, SavedLayer, layer_image, read_result, write_snapshot,
};
use super::load::{
    FirstStart, entry_in, interpreter_in, is_folder_in, load_region, read_only_list,
    standard_streams, world_blocks,
};
use super::region::{
    CHECKED_LIMIT, CheckedImage, ImageKey, KeptImage, Mapping, OpenImage, Region, clear,
    finish_clear, unmap_region,
};
use super::vcpu::{Input, answer_input, program_pieces};
use crate::elf;
use crate::layout::{
    self, CONTROL, HOST_PAGE, IMAGE_BASE, LAYER_BASE, PROGRAM, PROGRAM_LOW, READ_ONLY, REGION_BASE,
    TABLES,
};
use crate::snapshot::{self, State, Worker};

/// How a fresh world ended: its program ended, or it was kept where it waited.
pub(super) enum Done {
    Ended(Outcome),
    Kept(Snapshot),
}

impl HvfPlatform {
    /// Opens the image at `image_path` and checks it, unless this platform checked it unchanged
    /// before: the open file, its identity and its length. With `base_path`, the image is read
    /// over that base, which it must name (ADR kpw8); an image that keeps data in a base and is
    /// given none, or another, is [`Error::ImageBaseMismatch`]. With `shared_paths`, it is read
    /// with those shared images, in its order; images missing, out of order, others or more than it
    /// names are [`Error::ImageSharedMismatch`].
    fn check_image(
        &mut self,
        image_path: &Path,
        base_path: Option<&Path>,
        shared_paths: &[PathBuf],
    ) -> Result<CheckedImage, Error> {
        let unreadable = |path: &Path| Error::ImageUnreadable {
            path: path.to_path_buf(),
        };
        let open = |path: &Path| -> Result<OpenImage, Error> {
            let file = File::open(path).map_err(|_| unreadable(path))?;
            let meta = file.metadata().map_err(|_| unreadable(path))?;
            Ok((file, ImageKey::of(&meta), meta.len()))
        };
        let (file, key, len) = open(image_path)?;
        let base = base_path.map(open).transpose()?;
        let shared = shared_paths
            .iter()
            .map(|p| open(p))
            .collect::<Result<Vec<_>, _>>()?;
        let checked = CheckedImage {
            file,
            key,
            len,
            base,
            shared,
        };
        if checked.span() > layout::IMAGE_MAX {
            return Err(Error::ImageTooLarge {
                len: checked.span(),
            });
        }
        // The host verifies the whole image once, before the first world maps it: a damaged image
        // is refused. A later world maps the same unchanged files without the check.
        let pair = checked.key();
        if !self.checked.contains(&pair) {
            let shared: Vec<&Path> = shared_paths.iter().map(PathBuf::as_path).collect();
            let opened = match (base_path, shared.is_empty()) {
                (None, true) => MappedImage::open(image_path),
                (Some(base), true) => MappedImage::open_on(image_path, base),
                (base, false) => MappedImage::open_with(image_path, base, &shared),
            };
            match opened {
                Ok(_) => {}
                Err(poet_vm_layer::FsError::Image(
                    poet_vm_image::Error::NeedsBase { .. } | poet_vm_image::Error::WrongBase { .. },
                )) => {
                    return Err(Error::ImageBaseMismatch {
                        path: image_path.to_path_buf(),
                    });
                }
                Err(poet_vm_layer::FsError::Image(
                    poet_vm_image::Error::NeedsShared { .. }
                    | poet_vm_image::Error::WrongShared { .. },
                )) => {
                    return Err(Error::ImageSharedMismatch {
                        path: image_path.to_path_buf(),
                    });
                }
                Err(e) => {
                    return Err(Error::ImageDamaged {
                        path: image_path.to_path_buf(),
                        reason: e.to_string(),
                    });
                }
            }
            // The check read the paths, and the mapping uses the open files: they must be the same.
            let same = |path: &Path, key: ImageKey| {
                std::fs::metadata(path).is_ok_and(|m| ImageKey::of(&m) == key)
            };
            if !same(image_path, key)
                || base_path.zip(pair.1).is_some_and(|(p, k)| !same(p, k))
                || shared_paths.iter().zip(&pair.2).any(|(p, k)| !same(p, *k))
            {
                return Err(Error::ImageDamaged {
                    path: image_path.to_path_buf(),
                    reason: "the image was replaced while it was being checked".into(),
                });
            }
            if self.checked.len() == CHECKED_LIMIT {
                self.checked.clear();
            }
            self.checked.push(pair);
        }
        Ok(checked)
    }

    /// Records that the snapshot file `checked` names was checked or written, so a clone of it
    /// unchanged is not checked again.
    pub(super) fn mark_checked(&mut self, checked: Checked) {
        if self.snapshots.contains(&checked) {
            return;
        }
        if self.snapshots.len() == CHECKED_LIMIT {
            self.snapshots.clear();
        }
        self.snapshots.push(checked);
    }

    /// Opens the snapshot at `path`, checked by its digest unless this platform checked it
    /// unchanged before, or the world's caller says it was checked or written as the file is now
    /// (ADR a9w2), and reads its state.
    fn open_snapshot(
        &mut self,
        path: &Path,
        told: Option<Checked>,
    ) -> Result<(ExtentFile, State, Checked), Error> {
        let unreadable = || Error::SnapshotUnreadable {
            path: path.to_path_buf(),
        };
        let damaged = |reason: String| Error::SnapshotDamaged {
            path: path.to_path_buf(),
            reason,
        };
        let meta = std::fs::metadata(path).map_err(|_| unreadable())?;
        let key = ImageKey::of(&meta);
        let checked = told == Some(key.checked()) || self.snapshots.contains(&key.checked());
        let opened = if checked {
            ExtentFile::open_unchecked(path)
        } else {
            ExtentFile::open(path)
        };
        let file = opened.map_err(|e| match e {
            poet_vm_layer::ExtentFileError::Format(f) => damaged(f.to_string()),
            poet_vm_layer::ExtentFileError::Io { .. } => unreadable(),
        })?;
        // The check read the file it opened; the identity must still be the path's.
        let now = file.file().metadata().map_err(|_| unreadable())?;
        if ImageKey::of(&now) != key {
            return Err(damaged(
                "the snapshot was replaced while it was being checked".into(),
            ));
        }
        self.mark_checked(key.checked());
        let extent = file
            .extents()
            .find(snapshot::STATE)
            .ok_or_else(|| damaged("no state".into()))?;
        let bytes = file.read(extent).map_err(|_| unreadable())?;
        let state = State::decode(&bytes).map_err(|unread| match unread {
            snapshot::Unread::OtherVersion => Error::SnapshotOutdated {
                what: "its state is of another version",
            },
            snapshot::Unread::Damaged => damaged("the state is not one".into()),
        })?;
        Ok((file, state, key.checked()))
    }

    /// Validate and map a read-only clone and restore the reader before asking
    /// for the request. The caller keeps the image and snapshot immutable until
    /// return. The callback owns its wait and must handle cancellation while
    /// blocked. Return None to abandon this request without running the guest.
    pub fn run_waiting_clone(
        &mut self,
        world: &World,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let Some(path) = &world.clone_of else {
            return Err(Error::SnapshotRefused {
                reason: "a waiting clone needs a snapshot",
            });
        };
        if world.layer.is_some() || !world.input.is_empty() {
            return Err(Error::SnapshotRefused {
                reason: "a waiting clone needs a read-only world with no input yet",
            });
        }
        poet_vm::preflight(world, poet_vm::Operation::Run)?;
        let _held = crate::qos::hold(world.priority)?;
        let mut panic = None;
        let result = self.run_clone(world, path, || {
            if world.cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                return None;
            }
            // Return the region for clearing before propagating a caller panic.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(receive)) {
                Ok(bytes) => bytes,
                Err(payload) => {
                    panic = Some(payload);
                    None
                }
            }
        });
        if let Some(payload) = panic {
            std::panic::resume_unwind(payload);
        }
        result
    }

    /// Runs a clone of the snapshot at `path`: its memory mapped privately from the file, its
    /// thread's registers set, its waiting read answered with the world's input, then its
    /// threads run as any world's until the program ends.
    pub(super) fn run_clone(
        &mut self,
        world: &World,
        path: &Path,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let image_path = world
            .image
            .as_deref()
            .ok_or(Error::Host { call: "no image" })?;
        let checked = self.check_image(image_path, world.base.as_deref(), &world.shared)?;
        let len = checked.span();
        let (snap, state, identity) = self.open_snapshot(path, world.checked)?;
        if state.sentry_digest != sentry_digest() {
            return Err(Error::SnapshotOutdated {
                what: "another sentry made it",
            });
        }
        self.keep_image(&checked)?;
        let digest = {
            let kept = self.image.as_ref().ok_or(Error::Host {
                call: "no kept image",
            })?;
            kept.image()
                .map_err(|e| Error::ImageDamaged {
                    path: image_path.to_path_buf(),
                    reason: e.to_string(),
                })?
                .digest()
        };
        if digest != state.image_digest || len != state.image_len {
            return Err(Error::SnapshotMismatch {
                what: "the clone's image is not the snapshot's",
            });
        }
        if (state.hwcap, state.hwcap2) != (self.caps.hwcap, self.caps.hwcap2)
            || state.sctlr != self.sctlr
        {
            return Err(Error::SnapshotMismatch {
                what: "this machine's processor is not the snapshot's",
            });
        }
        // SAFETY: a plain read of the machine's counter.
        if state.deterministic.is_none() && unsafe { mach_absolute_time() } < state.counter {
            return Err(Error::SnapshotMismatch {
                what: "the machine's clock is behind the snapshot's, as after a restart",
            });
        }
        if state.pool_len > self.pool_len {
            return Err(Error::SnapshotMismatch {
                what: "this machine gives a smaller pool than the snapshot's",
            });
        }
        if state.slot as usize >= poet_vm_linux::MAX_THREADS {
            return Err(Error::SnapshotDamaged {
                path: path.to_path_buf(),
                reason: "a thread slot past the last".into(),
            });
        }
        let saved = SavedLayer::read(&snap)?;
        if saved.is_some() != world.layer.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "only a layered snapshot needs a new clone layer",
            });
        }
        let workers = if let Some(e) = snap.extents().find(snapshot::WORKERS) {
            let invalid = || Error::SnapshotDamaged {
                path: path.to_path_buf(),
                reason: "invalid parked threads".into(),
            };
            if e.len > ((poet_vm_linux::MAX_THREADS - 1) * Worker::SIZE) as u64 {
                return Err(invalid());
            }
            let workers = Worker::decode(&snap.read(e).map_err(|_| invalid())?, state.slot)
                .ok_or_else(invalid)?;
            if workers
                .iter()
                .any(|w| w.state.deterministic != state.deterministic)
            {
                return Err(invalid());
            }
            workers
        } else {
            Vec::new()
        };
        let ranges = snapshot::ranges(
            snap.extents()
                .iter()
                .filter(|e| !matches!(e.name, LAYER_DATA | LAYER_PATHS | snapshot::WORKERS))
                .map(|e| (e.name, e.offset, e.len)),
            state.pool_len,
        )
        .map_err(|reason| Error::SnapshotDamaged {
            path: path.to_path_buf(),
            reason: reason.into(),
        })?;
        let host_image = layer_image(world, image_path)?;
        let view = host_image.as_ref().map(|m| m.image());
        let prepare = self.prepare_clones && saved.is_none();
        let mut region = self.take_region(prepare.then_some(identity))?;
        if let Some(mark) = self.clone_probe {
            mark("ready");
        }
        let mut layer = None;
        let ran = (|| {
            if region.prepared.take().is_none() {
                for r in &ranges {
                    region.map_from_file(snap.file(), r.ipa, r.len, r.offset)?;
                }
            }
            let at = (CONTROL - REGION_BASE) as usize + 64;
            let base = if saved.is_some() { LAYER_BASE } else { 0 };
            if region.block.bytes()[at..at + 8] != base.to_le_bytes() {
                return Err(Error::SnapshotDamaged {
                    path: path.to_owned(),
                    reason: "layer and sentry disagree".into(),
                });
            }
            if let (Some(saved), Some(dest), Some(image)) = (saved, &world.layer, view.as_ref()) {
                let host = layer.insert(LayerHost::make(dest, image, false)?);
                saved.restore(&snap, host)?;
            }
            self.run_clone_in(&mut region, world, layer.as_mut(), &state, workers, receive)
        })();
        if let Some(layer) = layer {
            let path = layer.file.path().to_owned();
            layer.unmap();
            if ran.is_err() {
                let _ = std::fs::remove_file(path);
            }
        }
        // Never reuse a running world's private pages. Clear first, then prepare a
        // fresh mapping of the same open file while the caller is between calls.
        self.clearing = Some(if prepare && ran.is_ok() {
            crate::qos::spawn_alike(move || {
                let mut region = clear(region)?;
                for r in ranges {
                    region.map_from_file(snap.file(), r.ipa, r.len, r.offset)?;
                }
                region.prepared = Some(identity);
                Ok(region)
            })
        } else {
            crate::qos::spawn_alike(move || clear(region))
        });
        ran
    }

    fn run_clone_in(
        &mut self,
        region: &mut Region,
        world: &World,
        mut layer: Option<&mut LayerHost<'_, '_>>,
        state: &State,
        workers: Vec<Worker>,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let vcpu = self.vcpu;
        if let Some(mark) = self.clone_probe {
            mark("mapped");
        }
        // SAFETY: this platform's vCPU, on its own thread; nothing runs.
        unsafe { restore(vcpu, state, self.sctlr) }?;
        let mut input = Input {
            workers,
            bytes: receive().ok_or(Error::Cancelled)?,
            at: 0,
            pause: false,
        };
        // The read the world waited at is answered first: `x1` and `x2` are its buffer and length.
        let image = self
            .image
            .as_ref()
            .map_or(&[][..], |kept| kept.mapping.bytes());
        let ttbr0 = state.sys[4];
        let n = answer_input(
            region,
            image,
            ttbr0,
            state.regs[1],
            state.regs[2].min(poet_vm_linux::INPUT_READ),
            &mut input,
        )?;
        // SAFETY: as above.
        hv("hv_vcpu_set_reg", unsafe { hv_vcpu_set_reg(vcpu, X0, n) })?;
        if let Some(mark) = self.clone_probe {
            mark("restored");
        }
        let ended = self.run_threads(
            region,
            layer.as_deref_mut(),
            Ends::of(world),
            input,
            state.slot,
            Mode {
                clone_probe: self.clone_probe,
                seed: state.deterministic.map(|(position, _)| position),
                turn_time: state.deterministic.map_or(0, |(_, now)| now),
                ..Mode::default()
            },
        )?;
        if let Some(mark) = self.clone_probe {
            mark("ended");
        }
        if let Some(layer) = layer {
            layer.flush()?;
        }
        let record = read_result(region.block.bytes())?;
        Ok(Outcome {
            status: ended.status,
            output: ended.output,
            exits: ended.exits,
            reads: record.reads,
            elapsed_ticks: record.end.saturating_sub(record.start),
            frequency_hz: record.frequency,
            spills: ended.spills,
            spilled_bytes: ended.spilled_bytes,
            peak_memory: record.peak_blocks * BLOCK,
            counts: record.counts,
        })
    }

    /// The world with the program at `path` of its image as its program, found as `execve` finds
    /// it (ADR hf8d): from the working folder, each `#!` script replaced by its interpreter, with
    /// the interpreter, its argument and the script's path before the arguments after the first.
    fn program_of(&self, world: &World, image_path: &Path, path: &[u8]) -> Result<World, Error> {
        let kept = self.image.as_ref().ok_or(Error::Host {
            call: "no kept image",
        })?;
        let image = kept.image().map_err(|e| Error::ImageDamaged {
            path: image_path.to_path_buf(),
            reason: e.to_string(),
        })?;
        let dir = world.dir.as_deref().unwrap_or(b"/");
        let mut args = world.args.clone();
        let mut path = path.to_vec();
        for _ in 0..=poet_vm_linux::SCRIPT_REWRITES {
            let missing = || Error::ProgramNotFound {
                path: String::from_utf8_lossy(&path).into_owned(),
            };
            let full = match path.first() {
                Some(b'/') => path.clone(),
                Some(_) => [dir, b"/", &path].concat(),
                None => return Err(missing()),
            };
            let entry = entry_in(&image, &full).ok_or_else(missing)?;
            if entry.kind() != poet_vm_image::Kind::File || entry.mode() & 0o111 == 0 {
                return Err(missing());
            }
            let bytes = image.content(&entry).map_err(|_| missing())?;
            let Some((interp, arg)) = poet_vm_linux::script(bytes) else {
                return Ok(World {
                    program: bytes.to_vec(),
                    program_at: None,
                    args,
                    ..world.clone()
                });
            };
            // Linux's order: the interpreter, its argument, the script's path, then what came
            // after the old first word.
            let mut next = vec![interp.to_vec()];
            next.extend(arg.map(<[u8]>::to_vec));
            next.push(path.clone());
            next.extend(args.into_iter().skip(1));
            args = next;
            path = interp.to_vec();
        }
        Err(Error::ProgramNotFound {
            path: String::from_utf8_lossy(&path).into_owned(),
        })
    }

    /// Runs a world from its program; with `keep`, until it waits for input, kept at that path.
    pub(super) fn run_fresh(&mut self, world: &World, keep: Option<&Path>) -> Result<Done, Error> {
        let image_path = world
            .image
            .as_deref()
            .ok_or(Error::Host { call: "no image" })?;
        let checked = self.check_image(image_path, world.base.as_deref(), &world.shared)?;
        let len = checked.span();
        // A program given as bytes is checked before the image is mapped: a file that is not one
        // is refused first. Its interpreter, if it names one, is read from the image. A program
        // named by its path is found in the image once it is mapped.
        if world.program_at.is_none() {
            elf::check(&world.program)?;
        }
        self.keep_image(&checked)?;
        let found = match &world.program_at {
            Some(path) => Some(self.program_of(world, image_path, path)?),
            None => None,
        };
        let world = found.as_ref().unwrap_or(world);
        if found.is_some() {
            elf::check(&world.program)?;
        }
        let (program, interp, image_digest) = {
            let kept = self.image.as_ref().ok_or(Error::Host {
                call: "no kept image",
            })?;
            let image = kept.image().map_err(|e| Error::ImageDamaged {
                path: image_path.to_path_buf(),
                reason: e.to_string(),
            })?;
            let image_digest = image.digest();
            let (mut program, interp) =
                elf::load(&world.program, &[PROGRAM, PROGRAM_LOW], |path| {
                    interpreter_in(&image, path)
                })?;
            if let Some(path) = &self.scoped_read {
                let refused = || Error::Host {
                    call: "unsealed read target",
                };
                let mut entry = image.root().map_err(|_| refused())?;
                for part in path[1..].split(|&b| b == b'/') {
                    entry = image
                        .find_child(&entry, part)
                        .map_err(|_| refused())?
                        .ok_or_else(refused)?;
                }
                if interp.is_some() || entry.kind() != poet_vm_image::Kind::File {
                    return Err(refused());
                }
            }
            if let Some(dir) = &world.dir
                && !is_folder_in(&image, dir)
            {
                return Err(Error::FolderNotFound {
                    path: String::from_utf8_lossy(dir).into_owned(),
                });
            }
            let caps = Mode::of(world, false).caps(self.caps);
            program.aux.hwcap = caps.hwcap;
            program.aux.hwcap2 = caps.hwcap2;
            (program, interp.map(<[u8]>::to_vec), image_digest)
        };
        if let Some(journal) = &mut self.journal {
            journal
                .get_mut()
                .expect("the journal lock")
                .bind(&world.program, image_digest)?;
        }
        // The image as poet-vm reads it, for the layer made over it. It was checked.
        let host_image = layer_image(world, image_path)?;
        let image_view = host_image.as_ref().map(|m| m.image());
        // The region first: it waits for the last world's clear, so nothing else runs meanwhile.
        let mut region = self.take_region(None)?;
        if let (Some(probe), Some(_)) = (self.probe, &world.layer) {
            probe("before-layer", crate::footprint::process_footprint());
        }
        let made = |path: &Path, image| match world.resume_layer {
            true => LayerHost::resume(path, image),
            false => LayerHost::make(path, image, self.compact_build),
        };
        let mut layer = match (&world.layer, image_view.as_ref()) {
            (Some(path), Some(image)) => match made(path, image) {
                Ok(l) => Some(l),
                Err(e) => {
                    // The region goes back to be cleared, as after any world.
                    self.clearing = Some(crate::qos::spawn_alike(move || clear(region)));
                    return Err(e);
                }
            },
            _ => None,
        };
        if let (Some(probe), Some(_)) = (self.probe, &layer) {
            probe("layer-made", crate::footprint::process_footprint());
        }
        let snapshot = keep.is_some();
        let keep = keep.map(|path| Keep {
            path,
            image_digest,
            image_len: len,
        });
        let outcome = self.run_world(
            &mut region,
            world,
            (&program, interp.as_deref()),
            len,
            layer.as_mut(),
            keep,
        );
        if let Some(layer) = layer {
            // The VM stops mapping the layer before its memory goes. A run that failed leaves no
            // layer file: its contents are not those of a whole run. An earlier run's layer stays
            // as of its last flush, which this run did not reach.
            let path = layer.file.path().to_path_buf();
            layer.unmap();
            let missed_pause = snapshot && matches!(outcome, Ok(Done::Ended(_)));
            if (outcome.is_err() || missed_pause) && !world.resume_layer {
                let _ = std::fs::remove_file(&path);
            }
        }
        // The region is cleared after the world, whether it ended or failed: the next world waits
        // for the clear, so it reads only zeros.
        self.clearing = Some(crate::qos::spawn_alike(move || clear(region)));
        outcome
    }

    /// Waits for the last world's clear, and keeps its region for the next world.
    pub(super) fn wait_clear(&mut self) -> Result<(), Error> {
        let Some(handle) = self.clearing.take() else {
            return Ok(());
        };
        match finish_clear(handle) {
            Ok(region) => {
                self.region = Some(region);
                Ok(())
            }
            Err(e) => {
                // A failed clear left its region dropped on the host side; the VM must not map the
                // freed range, and nothing runs now.
                unmap_region(self.pool_len as usize);
                Err(e)
            }
        }
    }

    /// A zeroed region, or fresh mappings of exactly the file this clone checked.
    fn take_region(&mut self, next: Option<Checked>) -> Result<Region, Error> {
        self.wait_clear()?;
        if let Some(mut region) = self.region.take() {
            if region.prepared.is_some() && region.prepared != next {
                region.prepared = None;
                if let Err(error) = region.unmap_files() {
                    unmap_region(self.pool_len as usize);
                    return Err(error);
                }
            }
            return Ok(region);
        }
        Region::new(self.pool_len)
    }

    /// Maps the image in the VM at the image's address, then its base after it on a host page,
    /// unless the kept image is this one. A different image is unmapped first, and dropped with
    /// its mapping.
    fn keep_image(&mut self, checked: &CheckedImage) -> Result<(), Error> {
        let key = checked.key();
        if self.image.as_ref().is_some_and(|kept| kept.key == key) {
            return Ok(());
        }
        if let Some(old) = self.image.take() {
            // SAFETY: the VM maps the old image at this address, and nothing runs now.
            unsafe { hv_vm_unmap(IMAGE_BASE, old.mapping.len) };
        }
        let span = round_up(checked.span(), HOST_PAGE) as usize;
        let mapping = if checked.base.is_none() && checked.shared.is_empty() {
            Mapping::file(&checked.file, span)?
        } else {
            let page = |len: u64| round_up(len, HOST_PAGE) as usize;
            let mut parts = vec![(&checked.file, page(checked.len))];
            parts.extend(
                checked
                    .base
                    .iter()
                    .chain(&checked.shared)
                    .map(|(f, _, len)| (f, page(*len))),
            );
            Mapping::files(&parts)?
        };
        // Fail before mapping, after the previous image has been unmapped.
        #[cfg(test)]
        super::tests::recovery::check(&super::tests::recovery::MAP, "hv_vm_map")?;
        // SAFETY: the mapping is kept in `self.image` for as long as the VM maps it.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(
                    mapping.ptr.cast(),
                    IMAGE_BASE,
                    mapping.len,
                    HV_MEMORY_READ | HV_MEMORY_EXEC,
                ),
            )?;
        }
        self.image = Some(KeptImage {
            key,
            mapping,
            image_len: checked.len,
            base: checked
                .base
                .as_ref()
                .map(|(_, _, len)| (checked.base_at(), *len)),
            shared: checked.shared_places(),
        });
        Ok(())
    }

    /// Loads the program into the region and runs it to its end.
    fn run_world(
        &mut self,
        region: &mut Region,
        world: &World,
        (program, interp): (&elf::Program, Option<&[u8]>),
        len: u64,
        mut layer: Option<&mut LayerHost<'_, '_>>,
        keep: Option<Keep<'_>>,
    ) -> Result<Done, Error> {
        let input = Input {
            workers: Vec::new(),
            bytes: world.input.clone(),
            at: 0,
            pause: keep.is_some(),
        };
        // The image mapping depends on the scope. Set it before building the
        // tables, including the empty list when reusing an ordinary world.
        let at = (READ_ONLY - REGION_BASE) as usize;
        let block = region.block.bytes_mut();
        if let Some(path) = &self.scoped_read {
            block[at] = poet_vm_linux::read_only::SINGLE_READ;
            block[at + 1..at + 1 + path.len()].copy_from_slice(path);
            block[at + 1 + path.len()] = 0;
        } else {
            read_only_list(world, &mut block[at..at + poet_vm_linux::read_only::MAX])?;
        }
        let (sp, random_at) = load_region(
            region,
            &world.program,
            interp,
            program,
            FirstStart {
                args: &world.args,
                env: &world.env,
                dir: world.dir.as_deref(),
            },
            len,
            layer.as_ref().map_or(0, |l| l.mapping.len as u64),
        )?;
        if let Some(layer) = layer.as_ref() {
            layer.write_control(region.block.bytes_mut());
        }
        let base = self
            .image
            .as_ref()
            .map_or([len, 0, 0], KeptImage::base_words);
        let at = (CONTROL_BASE - REGION_BASE) as usize;
        region.block.bytes_mut()[at..at + 24].copy_from_slice(&base.map(u64::to_le_bytes).concat());
        let shared = self.image.as_ref().map_or(&[][..], |kept| &kept.shared[..]);
        let at = (CONTROL_SHARED - REGION_BASE) as usize;
        region.block.bytes_mut()[at..at + 8].copy_from_slice(&(shared.len() as u64).to_le_bytes());
        let table = (layout::SHARED_TABLE - REGION_BASE) as usize;
        for (k, (place, len)) in shared.iter().enumerate() {
            let at = table + k * 16;
            region.block.bytes_mut()[at..at + 16]
                .copy_from_slice(&[place.to_le_bytes(), len.to_le_bytes()].concat());
        }
        // The heap: from the program's segments, on a 2 MiB boundary, to the stack's reserve.
        let loaded = program
            .segments
            .iter()
            .map(|s| s.vaddr + s.memsz)
            .max()
            .unwrap_or(program.range.0);
        // The break starts on a 2 MiB boundary, so it never shares a block with the segments.
        let heap_base = round_up(loaded, BLOCK);
        if heap_base >= program.range.1 {
            return Err(Error::SegmentOutside);
        }
        let pool_blocks = world_blocks(world, region.pool_blocks());
        let control = (CONTROL - REGION_BASE) as usize;
        let out = (CONTROL_MEMORY_OUT - REGION_BASE) as usize;
        region.block.bytes_mut()[out..out + 8].fill(0);
        region.block.bytes_mut()[control + 24..control + 48].copy_from_slice(
            &[heap_base, pool_blocks, self.warm_reserve]
                .map(u64::to_le_bytes)
                .concat(),
        );

        let mode = Mode::of(world, self.ring);
        // A deterministic world's `AT_RANDOM` comes from its seed too, from a stream of its own.
        if let Some(seed) = mode.seed {
            let mut random = [0u8; 16];
            Seeded::new(!seed).fill(&mut random);
            let image = self
                .image
                .as_ref()
                .map_or(&[][..], |kept| kept.mapping.bytes());
            let mut done = 0usize;
            for layout::Piece { at, len, .. } in
                program_pieces(region, image, TABLES, random_at, 16, true)?
            {
                // SAFETY: `[at, at + len)` lies in the pool, the program's stack the host just
                // wrote, and no vCPU runs.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        random.as_ptr().add(done),
                        region.pool.ptr.add(at),
                        len,
                    );
                }
                done += len;
            }
        }
        let block = region.block.bytes_mut();
        let cpus = (CONTROL_CPUS - REGION_BASE) as usize;
        let world_cpus = if mode.seed.is_some() {
            DET_CPUS
        } else {
            world_cpus()
        }
        .min(world.cpus.map_or(u64::MAX, |n| u64::from(n.get())));
        block[cpus..cpus + 8].copy_from_slice(&world_cpus.to_le_bytes());
        let caps = (CONTROL_CAPS - REGION_BASE) as usize;
        let presented = mode.caps(self.caps);
        block[caps..caps + 16].copy_from_slice(
            &[presented.hwcap, presented.hwcap2]
                .map(u64::to_le_bytes)
                .concat(),
        );
        // A deterministic world: its flag, the memory it is told of, and its fixed wall clock.
        let det = (CONTROL_DETERMINISTIC - REGION_BASE) as usize;
        let (flag, ram) = match mode.seed {
            Some(_) => (1u64, DET_RAM.min(pool_blocks * BLOCK)),
            None => (0, 0),
        };
        block[det..det + 16].copy_from_slice(&[flag, ram].map(u64::to_le_bytes).concat());
        if mode.seed.is_some() {
            let epoch = (CONTROL_EPOCH - REGION_BASE) as usize;
            block[epoch..epoch + 8].copy_from_slice(&DET_EPOCH_NS.to_le_bytes());
        }

        // Whether the world has a port of its caller's, so its sockets make links.
        let open = (CONTROL_BOUNDARY - REGION_BASE) as usize;
        block[open..open + 8].copy_from_slice(&u64::from(world.boundary.is_open()).to_le_bytes());

        // The standard streams the caller gave, and which of them are sockets.
        let at = (CONTROL_STREAMS - REGION_BASE) as usize;
        block[at..at + 8].copy_from_slice(&standard_streams(world)?.to_le_bytes());

        // The ring's flag: 1 on, 0 off. The control block holds it at its own offset.
        let flag = (poet_vm_ring::CONTROL_RING_ON - REGION_BASE) as usize;
        block[flag..flag + 8].copy_from_slice(&u64::from(mode.ring).to_le_bytes());

        // SAFETY: the VM maps the region and the image, both kept by this platform.
        // SAFETY: the vCPU belongs to this platform and this thread.
        unsafe { self.start_registers(program.entry, sp, mode.counter_el0()) }?;
        let mut ended = self.run_threads(
            region,
            layer.as_deref_mut(),
            Ends::of(world),
            input,
            0,
            mode,
        )?;
        if let Some(paused) = ended.paused.take() {
            let Some(keep) = keep else {
                return Err(Error::Host {
                    call: "a world kept with no path",
                });
            };
            let state = State {
                image_digest: keep.image_digest,
                sentry_digest: sentry_digest(),
                image_len: keep.image_len,
                pool_len: region.pool.len as u64,
                hwcap: self.caps.hwcap,
                hwcap2: self.caps.hwcap2,
                sctlr: self.sctlr,
                warm_reserve: self.warm_reserve,
                ..paused.reader
            };
            let mut workers = Vec::new();
            for wait in paused.waits {
                let state = paused
                    .registers
                    .iter()
                    .find(|s| s.slot == wait.slot)
                    .cloned()
                    .ok_or(Error::SnapshotRefused {
                        reason: "a parked thread did not save its registers",
                    })?;
                workers.push(Worker {
                    state: State {
                        deterministic: paused.reader.deterministic,
                        ..state
                    },
                    wait,
                });
            }
            let saved = layer.map(LayerHost::snapshot_bytes).transpose()?;
            return write_snapshot(region, &state, keep.path, ended.output, saved, workers)
                .map(Done::Kept);
        }
        if let Some(layer) = layer {
            // The program has ended: the layer's file is written whole.
            layer.flush()?;
        }
        let record = read_result(region.block.bytes())?;
        Ok(Done::Ended(Outcome {
            status: ended.status,
            output: ended.output,
            exits: ended.exits,
            reads: record.reads,
            // Both ticks are the guest's counter, which the sentry read: the host's counter is
            // another clock, which stops while the Mac sleeps and the guest's does not.
            elapsed_ticks: record.end.saturating_sub(record.start),
            frequency_hz: record.frequency,
            spills: ended.spills,
            spilled_bytes: ended.spilled_bytes,
            peak_memory: record.peak_blocks * BLOCK,
            counts: record.counts,
        }))
    }
}
