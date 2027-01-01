//! Host-side writable layer mapping, spilling, snapshots, and sentry result decoding.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use poet_vm::{Count, Counts, Error, ReadSummary, Snapshot, World};
use poet_vm_image::layer::Capacity;
use poet_vm_layer::{ExtentFile, LayerFile, MappedImage, Pages};
use poet_vm_linux::{LayerZone, counts};

use super::ffi::{
    BLOCK, CONTROL_COMPACT, HV_MEMORY_READ, HV_MEMORY_RWX, LAYER_BUDGET, LAYER_CAPACITY,
    MAGIC_RESULT, MAP_FIXED, MAP_PRIVATE, PROT_READ, hv, hv_vm_map, hv_vm_unmap, mmap, round_up,
};
use super::region::{ImageKey, Mapping, Region, dirty_blocks};
use super::vcpu::Paused;
use crate::layout::{self, CONTROL, HOST_PAGE, LAYER_BASE, POOL_BASE, REGION_BASE, RESULT};
use crate::snapshot::{self, State, Worker};

pub(super) fn layer_image(world: &World, path: &Path) -> Result<Option<MappedImage>, Error> {
    if world.layer.is_none() {
        return Ok(None);
    }
    let mapped = match (world.base.as_deref(), world.shared.is_empty()) {
        (None, true) => MappedImage::open_unchecked(path),
        (Some(base), true) => MappedImage::open_on_unchecked(path, base),
        (base, false) => MappedImage::open_with_unchecked(
            path,
            base,
            &world
                .shared
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
        ),
    };
    mapped.map(Some).map_err(|e| Error::ImageDamaged {
        path: path.to_owned(),
        reason: e.to_string(),
    })
}

// Extent names below the first guest address, just after the CPU state.
pub(super) const LAYER_DATA: u64 = 1;
pub(super) const LAYER_PATHS: u64 = 2;

pub(super) struct SavedLayer {
    data: poet_vm_image::extents::Extent,
    paths: poet_vm_image::extents::Extent,
}

impl SavedLayer {
    pub(super) fn read(snap: &ExtentFile) -> Result<Option<Self>, Error> {
        let find = |name| snap.extents().iter().find(|e| e.name == name);
        match (find(LAYER_DATA), find(LAYER_PATHS)) {
            (None, None) => Ok(None),
            (Some(data), Some(paths)) if paths.len == LayerZone::PATHS_LEN as u64 => {
                Ok(Some(Self { data, paths }))
            }
            _ => Err(Error::SnapshotDamaged {
                path: snap.path().to_owned(),
                reason: "incomplete layer or descriptor paths".into(),
            }),
        }
    }

    pub(super) fn restore(
        &self,
        snap: &ExtentFile,
        host: &mut LayerHost<'_, '_>,
    ) -> Result<(), Error> {
        let damaged = || Error::SnapshotDamaged {
            path: snap.path().to_owned(),
            reason: "invalid saved layer".into(),
        };
        let layout = host.file.layout();
        if !(layout.data_off..=layout.total).contains(&self.data.len) {
            return Err(damaged());
        }
        let bytes = host.mapping.bytes_mut();
        snap.file()
            .read_exact_at(&mut bytes[..layout.data_off as usize], self.data.offset)
            .map_err(|_| damaged())?;
        let start = host.paths_at as usize;
        snap.file()
            .read_exact_at(
                &mut bytes[start..start + LayerZone::PATHS_LEN],
                self.paths.offset,
            )
            .map_err(|_| damaged())?;
        // The guest already counts these pages as spilled. Back them with the clone's file
        // before any further write can copy a page or the final flush can skip it.
        let valid = host
            .file
            .apply(|layer| {
                let (used, spilled) = layer.data_pages();
                Ok(layer.layout() == layout && used == spilled)
            })
            .map_err(|_| damaged())?;
        if !valid {
            return Err(damaged());
        }
        let pages = host.file.spilled_bytes().map_err(|_| damaged())?;
        if pages.end != self.data.len {
            return Err(damaged());
        }
        // Stream the data to disk without populating the whole anonymous mapping.
        let mut buffer = vec![0; (pages.end - pages.start).min(1 << 20) as usize];
        let mut at = pages.start;
        while at < pages.end {
            let n = buffer.len().min((pages.end - at) as usize);
            snap.file()
                .read_exact_at(&mut buffer[..n], self.data.offset + at)
                .map_err(|_| damaged())?;
            host.reader
                .write_all_at(&buffer[..n], at)
                .map_err(|_| Error::LayerUnwritable {
                    path: host.file.path().to_owned(),
                })?;
            at += n as u64;
        }
        host.map_from_file(pages.start, pages.end - pages.start)
    }
}

/// Where a world is kept when it waits for input, and what a clone of it must match.
pub(super) struct Keep<'p> {
    pub(super) path: &'p Path,
    pub(super) image_digest: [u8; 32],
    pub(super) image_len: u64,
}

/// Writes the snapshot of a world that waits: its state, the sentry's block and every pool block
/// the world used, as runs, into an extent file at `path`.
pub(super) fn write_snapshot(
    region: &Region,
    state: &State,
    path: &Path,
    output: Vec<u8>,
    saved: Option<(&[u8], &[u8])>,
    workers: Vec<Worker>,
) -> Result<Snapshot, Error> {
    let encoded = state.encode();
    let blocks = dirty_blocks(region.block.bytes(), region.pool_blocks());
    let runs = snapshot::runs(&blocks);
    let mut extents: Vec<(u64, &[u8])> = Vec::with_capacity(runs.len() + 2);
    extents.push((snapshot::STATE, &encoded));
    if let Some((data, paths)) = saved {
        extents.push((LAYER_DATA, data));
        extents.push((LAYER_PATHS, paths));
    }
    let mut parked = Vec::new();
    for worker in workers {
        worker.append(&mut parked);
    }
    if !parked.is_empty() {
        extents.push((snapshot::WORKERS, &parked));
    }
    extents.push((REGION_BASE, region.block.bytes()));
    for (first, count) in runs {
        let at = (first * BLOCK) as usize;
        let n = (count * BLOCK) as usize;
        extents.push((POOL_BASE + first * BLOCK, &region.pool.bytes()[at..at + n]));
    }
    let memory = extents[1..].iter().map(|(_, b)| b.len() as u64).sum();
    let unwritable = || Error::SnapshotUnwritable {
        path: path.to_path_buf(),
    };
    if saved.is_some() && path.symlink_metadata().is_ok() {
        return Err(unwritable());
    }
    let file = ExtentFile::write(path, &extents).map_err(|_| unwritable())?;
    // The file as it is now at `path`: open and read again after its rename into place.
    let key = ImageKey::of(&file.file().metadata().map_err(|_| unwritable())?);
    Ok(Snapshot {
        path: path.to_path_buf(),
        digest: file.digest(),
        checked: key.checked(),
        memory,
        output,
    })
}

/// What the sentry wrote at the end of a run.
pub(super) struct Record {
    pub(super) start: u64,
    pub(super) end: u64,
    pub(super) frequency: u64,
    pub(super) reads: ReadSummary,
    /// The sentry's counts, when it kept them.
    pub(super) counts: Option<Counts>,
    /// The most pool blocks the world held at once.
    pub(super) peak_blocks: u64,
}

/// How the vCPU's run ended: the program's status, its output, the exits and the spills.
pub(super) struct Ended {
    pub(super) status: i32,
    pub(super) output: Vec<u8>,
    pub(super) exits: u64,
    pub(super) spills: u64,
    pub(super) spilled_bytes: u64,
    /// The registers of the thread that waited for input, when the world was kept there.
    pub(super) paused: Option<Paused>,
}

/// The layer's memory as `LayerFile` sees it: the host's mapping of the guest's layer.
pub(super) struct GuestLayer {
    ptr: *mut u8,
    len: usize,
}

impl AsRef<[u8]> for GuestLayer {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `ptr` is a mapping of at least `len` bytes, kept by the `LayerHost` that holds
        // this value; the guest does not run while the host reads it.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl AsMut<[u8]> for GuestLayer {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: as for `as_ref`; the guest does not run while the host writes it.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

/// A world's layer on the host: the mapping the VM sees at `LAYER_BASE`, which holds
/// the layer and then the descriptors' paths, and the file of the layer over it.
pub(super) struct LayerHost<'i, 'a> {
    compact: bool,
    pub(super) mapping: Mapping,
    pub(super) file: LayerFile<'i, 'a, GuestLayer>,
    /// Maps spilled pages and, on new files, receives the snapshot's spilled bytes.
    reader: File,
    /// Where the paths start, from `LAYER_BASE`.
    paths_at: u64,
    mapped: bool,
}

impl<'i, 'a> LayerHost<'i, 'a> {
    pub(super) fn snapshot_bytes(&mut self) -> Result<(&[u8], &[u8]), Error> {
        self.flush()?;
        let used = self
            .file
            .spilled_bytes()
            .map_err(|_| Error::LayerUnwritable {
                path: self.file.path().to_owned(),
            })?
            .end as usize;
        let bytes = self.mapping.bytes();
        let paths = self.paths_at as usize;
        Ok((&bytes[..used], &bytes[paths..paths + LayerZone::PATHS_LEN]))
    }

    /// Maps the layer's memory in the VM and makes the empty layer in it, with its file at `path`.
    pub(super) fn make(
        path: &std::path::Path,
        image: &'i poet_vm_image::Image<'a>,
        compact: bool,
    ) -> Result<LayerHost<'i, 'a>, Error> {
        // A run makes its layer: a file that is there is refused, not truncated.
        if std::fs::symlink_metadata(path).is_ok() {
            return Err(Error::LayerExists {
                path: path.to_path_buf(),
            });
        }
        let capacity = if compact {
            Capacity {
                entries: 8192,
                path_bytes: 1 << 20,
                extents: 8192,
                data_pages: 1 << 14,
            }
        } else {
            LAYER_CAPACITY
        };
        let lay = poet_vm_image::layer::LayerLayout::new(capacity).ok_or(Error::Host {
            call: "the layer's layout",
        })?;
        let paths_at = round_up(lay.total, HOST_PAGE);
        let len = round_up(paths_at + LayerZone::PATHS_LEN as u64, BLOCK);
        let mapping = Mapping::anonymous(len as usize)?;
        // SAFETY: the mapping is kept by this value until `unmap` takes it out of the VM.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(mapping.ptr.cast(), LAYER_BASE, mapping.len, HV_MEMORY_RWX),
            )?;
        }
        let memory = GuestLayer {
            ptr: mapping.ptr,
            len: lay.total as usize,
        };
        let file = match LayerFile::create_in(path, image, capacity, layer_budget(compact), memory)
        {
            Ok(f) => f,
            Err(_) => {
                // SAFETY: mapped just above; nothing runs.
                unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
                return Err(Error::LayerUnwritable {
                    path: path.to_path_buf(),
                });
            }
        };
        let Ok(reader) = File::options().read(true).write(true).open(path) else {
            // SAFETY: mapped just above; nothing runs.
            unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
            return Err(Error::LayerUnwritable {
                path: path.to_path_buf(),
            });
        };
        Ok(LayerHost {
            compact,
            mapping,
            file,
            reader,
            paths_at,
            mapped: true,
        })
    }

    /// Maps the memory of the layer an earlier run wrote at `path` over `image` in the VM, and
    /// takes the layer up from its file as of its last flush: its tables are read into the
    /// memory, and its data pages are mapped from the file, privately and read-only, as a spill
    /// leaves them. A file that is not there, or is not a whole layer over this image, is
    /// `LayerRefused`, and nothing is mapped.
    pub(super) fn resume(
        path: &std::path::Path,
        image: &'i poet_vm_image::Image<'a>,
    ) -> Result<LayerHost<'i, 'a>, Error> {
        let refused = || Error::LayerRefused {
            path: path.to_path_buf(),
        };
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Err(refused());
        };
        if !meta.is_file() {
            return Err(refused());
        }
        let reader = File::open(path).map_err(|_| refused())?;
        let mut page = vec![0u8; poet_vm_image::PAGE as usize];
        std::os::unix::fs::FileExt::read_exact_at(&reader, &mut page, 0).map_err(|_| refused())?;
        let header = poet_vm_image::layer::FileHeader::read(&page, image).map_err(|_| refused())?;
        let lay = header.layout;
        let paths_at = round_up(lay.total, HOST_PAGE);
        let len = round_up(paths_at + LayerZone::PATHS_LEN as u64, BLOCK);
        if len > layout::LAYER_MAX {
            return Err(refused());
        }
        let mapping = Mapping::anonymous(len as usize)?;
        // SAFETY: the mapping is kept by this value until `unmap` takes it out of the VM.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(mapping.ptr.cast(), LAYER_BASE, mapping.len, HV_MEMORY_RWX),
            )?;
        }
        let memory = GuestLayer {
            ptr: mapping.ptr,
            len: lay.total as usize,
        };
        let opened = LayerFile::open_in(path, image, LAYER_BUDGET, memory, Pages::Left)
            .and_then(|mut file| file.spilled_bytes().map(|range| (file, range)));
        let (file, range) = match opened {
            Ok(opened) => opened,
            Err(_) => {
                // SAFETY: mapped just above; nothing runs.
                unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
                return Err(refused());
            }
        };
        let mut host = LayerHost {
            compact: false,
            mapping,
            file,
            reader,
            paths_at,
            mapped: true,
        };
        if let Err(e) = host.map_from_file(range.start, range.end - range.start) {
            host.unmap();
            return Err(e);
        }
        Ok(host)
    }

    /// Writes the layer's words of the control block (see `poet-vm-sentry`).
    pub(super) fn write_control(&self, region: &mut [u8]) {
        let flag = (CONTROL_COMPACT - REGION_BASE) as usize;
        region[flag..flag + 8].copy_from_slice(&u64::from(self.compact).to_le_bytes());
        let at = (CONTROL - REGION_BASE) as usize + 64;
        let words = [
            LAYER_BASE,
            self.file.layout().total,
            u64::from(layer_budget(self.compact)),
            LAYER_BASE + self.paths_at,
        ];
        region[at..at + 32].copy_from_slice(&words.map(u64::to_le_bytes).concat());
    }

    /// Spills the data pages the sentry names, then maps them back from the file, privately and
    /// read-only, so they are clean file pages the world is not charged for.
    /// The guest is stopped.
    /// Gives the bytes spilled.
    pub(super) fn spill(&mut self, first: u64, count: u64) -> Result<u64, Error> {
        let path = self.file.path().to_path_buf();
        let unwritable = || Error::LayerUnwritable { path: path.clone() };
        let (first, count) = (
            u32::try_from(first).map_err(|_| unwritable())?,
            u32::try_from(count).map_err(|_| unwritable())?,
        );
        let range = self.file.spill(first, count).map_err(|_| unwritable())?;
        let (start, len) = (range.start, range.end - range.start);
        self.map_from_file(start, len)?;
        Ok(len)
    }

    /// Replaces the layer's memory at `start`, `len` bytes, with the file's pages at the same
    /// offset, mapped privately and read-only, in the process and in the VM. The guest is
    /// stopped.
    fn map_from_file(&mut self, start: u64, len: u64) -> Result<(), Error> {
        if len == 0 {
            return Ok(());
        }
        if !start.is_multiple_of(HOST_PAGE)
            || !len.is_multiple_of(HOST_PAGE)
            || start + len > self.paths_at
        {
            return Err(Error::Host {
                call: "a spill that is not whole host pages of the layer",
            });
        }
        // SAFETY: the range lies in this mapping; it leaves the VM, is replaced by the file's
        // pages at the same offset, and comes back read-only. The guest does not run.
        unsafe {
            let at = self.mapping.ptr.add(start as usize);
            hv("hv_vm_unmap", hv_vm_unmap(LAYER_BASE + start, len as usize))?;
            let mapped = mmap(
                at.cast(),
                len as usize,
                PROT_READ,
                MAP_PRIVATE | MAP_FIXED,
                self.reader.as_raw_fd(),
                start as i64,
            );
            if mapped as isize == -1 || mapped.cast::<u8>() != at {
                return Err(Error::Host { call: "mmap" });
            }
            hv(
                "hv_vm_map",
                hv_vm_map(at.cast(), LAYER_BASE + start, len as usize, HV_MEMORY_READ),
            )?;
        }
        Ok(())
    }

    /// Writes the layer's file whole for a reader on this system: the host's page cache holds it,
    /// so no sync waits for the disk.
    pub(super) fn flush(&mut self) -> Result<(), Error> {
        self.file
            .flush_unsynced()
            .map(|_| ())
            .map_err(|_| Error::LayerUnwritable {
                path: self.file.path().to_path_buf(),
            })
    }

    /// Takes the layer out of the VM; its memory goes when this value is dropped.
    pub(super) fn unmap(mut self) {
        if self.mapped {
            // SAFETY: the VM maps the layer here, and nothing runs.
            unsafe { hv_vm_unmap(LAYER_BASE, self.mapping.len) };
            self.mapped = false;
        }
    }
}

fn layer_budget(compact: bool) -> u32 {
    if compact { 256 } else { LAYER_BUDGET }
}

pub(super) fn read_result(region: &[u8]) -> Result<Record, Error> {
    let at = (RESULT - REGION_BASE) as usize;
    let word = |i: usize| {
        u64::from_le_bytes(
            region[at + i * 8..at + i * 8 + 8]
                .try_into()
                .expect("an 8-byte slice is a [u8; 8]"),
        )
    };
    if word(0) != MAGIC_RESULT {
        return Err(Error::Host {
            call: "the sentry's result block",
        });
    }
    Ok(Record {
        start: word(1),
        end: word(2),
        frequency: word(3),
        reads: ReadSummary {
            entries: word(4),
            misses: word(5),
            incomplete: word(6) != 0,
        },
        counts: (word(counts::FLAG_WORD) == 1).then(|| Counts {
            counters: counts::COUNTERS
                .iter()
                .enumerate()
                .map(|(i, c)| Count {
                    name: c.name,
                    unit: c.unit,
                    value: word(counts::FIRST_WORD + i),
                })
                .collect(),
        }),
        peak_blocks: word(counts::PEAK_WORD),
    })
}
