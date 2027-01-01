//! Host memory mappings, VM regions, dirty-block clearing, kept vCPUs, and checked image handles.

use std::fs::File;
use std::os::fd::AsRawFd;
use std::thread::JoinHandle;

use poet_vm::{Checked, Error};

use super::ffi::{
    BLOCK, ExitInfo, HV_MEMORY_RWX, MADV_FREE_REUSABLE, MAP_ANON, MAP_FIXED, MAP_PRIVATE,
    PROT_READ, PROT_WRITE, hv, hv_vcpu_create, hv_vcpu_destroy, hv_vm_map, hv_vm_unmap, madvise,
    mincore, mmap, munmap, round_up, sysctlbyname,
};
use crate::layout::{
    self, DIRTY, HOST_PAGE, POOL_BASE, POOL_MAX, REGION_BASE, REGION_SIZE, SPARSE,
};

/// A host mapping, unmapped when dropped.
pub(super) struct Mapping {
    pub(super) ptr: *mut u8,
    pub(super) len: usize,
}

// SAFETY: a mapping is owned by one value. It moves to the clearing thread only after a world has
// ended, and it comes back before the next world runs; no vCPU reads or
// writes it while it is away.
unsafe impl Send for Mapping {}

impl Mapping {
    pub(super) fn anonymous(len: usize) -> Result<Mapping, Error> {
        // SAFETY: an anonymous private mapping; checked below.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(Error::Host { call: "mmap" });
        }
        Ok(Mapping {
            ptr: ptr.cast(),
            len,
        })
    }

    pub(super) fn file(file: &File, len: usize) -> Result<Mapping, Error> {
        // SAFETY: a private read-only mapping of the file; checked below. The length is rounded to
        // the host page, so the mapping covers the whole image.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(Error::Host { call: "mmap" });
        }
        Ok(Mapping {
            ptr: ptr.cast(),
            len,
        })
    }

    /// Two files mapped one after the other, read-only, as one mapping: `first` for `first_len`
    /// bytes, then `second` for `second_len`, each a whole number of host pages (ADR kpw8).
    /// Maps `parts`, each a file and the length it takes, one after the other in one range.
    pub(super) fn files(parts: &[(&File, usize)]) -> Result<Mapping, Error> {
        // The range is reserved first, so the files land next to each other.
        let whole = Mapping::anonymous(parts.iter().map(|p| p.1).sum())?;
        let mut at = 0;
        for &(file, len) in parts {
            // SAFETY: a private read-only mapping of the file over part of the range reserved
            // above, which this function owns; checked below.
            let ptr = unsafe {
                mmap(
                    whole.ptr.add(at).cast(),
                    len,
                    PROT_READ,
                    MAP_PRIVATE | MAP_FIXED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr as isize == -1 {
                return Err(Error::Host { call: "mmap" });
            }
            at += len;
        }
        Ok(whole)
    }

    pub(super) fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is `len` bytes, owned by this value, and not aliased.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    pub(super) fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping is `len` bytes, owned by this value.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping was made with this length, and the VM no longer maps it.
        unsafe { munmap(self.ptr.cast(), self.len) };
    }
}

/// A world's memory: the sentry's block at `REGION_BASE` and the pool at `POOL_BASE`,
/// both mapped in the VM for the platform's life.
pub(super) struct Region {
    pub(super) block: Mapping,
    pub(super) pool: Mapping,
    /// The ranges a clone maps privately from its snapshot's file, by guest address and length:
    /// the clear replaces them with fresh memory instead of zeroing them.
    pub(super) from_file: Vec<(u64, u64)>,
    /// Only a complete, pristine set of private mappings has a key.
    pub(super) prepared: Option<Checked>,
}

impl Region {
    /// Maps a new region in the VM, with a pool of `pool_len` bytes.
    pub(super) fn new(pool_len: u64) -> Result<Region, Error> {
        let block = Mapping::anonymous(REGION_SIZE as usize)?;
        let pool = Mapping::anonymous(pool_len as usize)?;
        // SAFETY: both are mapped at their addresses until `unmap`, and dropped only after it.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(block.ptr.cast(), REGION_BASE, block.len, HV_MEMORY_RWX),
            )?;
            if let Err(e) = hv(
                "hv_vm_map",
                hv_vm_map(pool.ptr.cast(), POOL_BASE, pool.len, HV_MEMORY_RWX),
            ) {
                hv_vm_unmap(REGION_BASE, block.len);
                return Err(e);
            }
        }
        Ok(Region {
            block,
            pool,
            from_file: Vec::new(),
            prepared: None,
        })
    }

    /// Whether the guest address `ipa` lies in a range mapped from a snapshot.
    fn in_file(&self, ipa: u64) -> bool {
        self.from_file
            .iter()
            .any(|&(at, len)| (at..at + len).contains(&ipa))
    }

    /// The host's mapping of the guest address `ipa`, in the sentry's block or the pool, for `len`
    /// bytes; `None` outside them.
    fn host(&self, ipa: u64, len: u64) -> Option<*mut u8> {
        let inside = |base: u64, m: &Mapping| {
            (ipa >= base && ipa.checked_add(len)? <= base + m.len as u64)
                // SAFETY: the offset lies inside the mapping, checked just above.
                .then(|| unsafe { m.ptr.add((ipa - base) as usize) })
        };
        inside(REGION_BASE, &self.block).or_else(|| inside(POOL_BASE, &self.pool))
    }

    /// Maps `len` bytes of `file` at `offset` privately over the guest range at `ipa`: the range
    /// leaves the VM, the host's memory under it is replaced, and it comes back (ADR jup3's rule
    /// for host memory the VM maps). The clone is charged only the pages it writes.
    pub(super) fn map_from_file(
        &mut self,
        file: &File,
        ipa: u64,
        len: u64,
        offset: u64,
    ) -> Result<(), Error> {
        let at = self.host(ipa, len).ok_or(Error::Host {
            call: "a snapshot range outside the region",
        })?;
        // SAFETY: the range lies in this region's mappings; it leaves the VM before its host
        // memory is replaced, and comes back after. No vCPU runs.
        unsafe {
            hv("hv_vm_unmap", hv_vm_unmap(ipa, len as usize))?;
            let mapped = mmap(
                at.cast(),
                len as usize,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_FIXED,
                file.as_raw_fd(),
                offset as i64,
            );
            self.from_file.push((ipa, len));
            if mapped as isize == -1 || mapped.cast::<u8>() != at {
                return Err(Error::Host { call: "mmap" });
            }
            hv(
                "hv_vm_map",
                hv_vm_map(at.cast(), ipa, len as usize, HV_MEMORY_RWX),
            )
        }
    }

    /// Replaces every range mapped from a snapshot with fresh anonymous memory, which reads as
    /// zero: what a clone wrote goes with it, and the file is no longer mapped.
    pub(super) fn unmap_files(&mut self) -> Result<(), Error> {
        for (ipa, len) in std::mem::take(&mut self.from_file) {
            let at = self.host(ipa, len).ok_or(Error::Host {
                call: "a snapshot range outside the region",
            })?;
            // SAFETY: as in `map_from_file`; no vCPU runs during a clear.
            unsafe {
                hv_vm_unmap(ipa, len as usize);
                let mapped = mmap(
                    at.cast(),
                    len as usize,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANON | MAP_FIXED,
                    -1,
                    0,
                );
                if mapped as isize == -1 || mapped.cast::<u8>() != at {
                    return Err(Error::Host { call: "mmap" });
                }
                hv(
                    "hv_vm_map",
                    hv_vm_map(at.cast(), ipa, len as usize, HV_MEMORY_RWX),
                )?;
            }
        }
        Ok(())
    }

    /// The pool's blocks.
    pub(super) fn pool_blocks(&self) -> u64 {
        self.pool.len as u64 / BLOCK
    }
}

/// Takes a region out of the VM. An unmapped range is refused by the framework; that is ignored.
pub(super) fn unmap_region(pool_len: usize) {
    // SAFETY: nothing runs; the ranges are the region's addresses.
    unsafe {
        hv_vm_unmap(REGION_BASE, REGION_SIZE as usize);
        hv_vm_unmap(POOL_BASE, pool_len);
    }
}

/// The pool a world may use: the machine's memory, up to `POOL_MAX`, in whole blocks.
/// Only the blocks a program touches cost memory, so this is a limit and not a reservation.
pub(super) fn pool_len() -> u64 {
    let mut bytes = 0u64;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: the name is NUL-terminated, and `bytes` holds the 8 bytes `hw.memsize` gives.
    let ok = unsafe {
        sysctlbyname(
            c"hw.memsize".as_ptr().cast(),
            (&mut bytes as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    let bytes = if ok && bytes > 0 { bytes } else { 8 << 30 };
    bytes.min(POOL_MAX) / BLOCK * BLOCK
}

/// The pool blocks the dirty set in the sentry's block names, in order.
pub(super) fn dirty_blocks(block: &[u8], pool_blocks: u64) -> Vec<u64> {
    let at = (DIRTY - REGION_BASE) as usize;
    let mut out = Vec::new();
    for w in 0..pool_blocks.div_ceil(64) {
        let i = at + w as usize * 8;
        let mut bits = u64::from_le_bytes(
            block[i..i + 8]
                .try_into()
                .expect("an 8-byte slice is a [u8; 8]"),
        );
        while bits != 0 {
            let b = w * 64 + u64::from(bits.trailing_zeros());
            if b < pool_blocks {
                out.push(b);
            }
            bits &= bits - 1;
        }
    }
    out
}

/// Zeroes what a world used, and gives those pages back to the host.
/// The pool blocks the dirty set names are zeroed, then the whole sentry's block, which
/// holds the dirty set: a pool block the world never used is still zero, as no table mapped it.
/// The pages are released only after that, so whatever the host keeps or refills on the next
/// touch is zero too.
pub(super) fn clear(mut region: Region) -> Result<Region, Error> {
    let blocks = dirty_blocks(region.block.bytes(), region.pool_blocks());
    // At most 16 MiB dirty. A short program can touch only a few pages of each block.
    let small = blocks.len() <= 8;
    for b in blocks {
        // A block a clone mapped from its snapshot is replaced whole below, never written.
        if region.in_file(POOL_BASE + b * BLOCK) {
            continue;
        }
        let at = (b * BLOCK) as usize;
        let block = &mut region.pool.bytes_mut()[at..at + BLOCK as usize];
        // For a large build only check residency on the sentry's sparse blocks.
        if small || is_sparse(region.block.bytes(), b) {
            zero_held(block)?;
        } else {
            block.fill(0);
        }
        // SAFETY: the block lies in the pool mapping, which the VM does not run against now.
        if unsafe {
            madvise(
                region.pool.ptr.add(at).cast(),
                BLOCK as usize,
                MADV_FREE_REUSABLE,
            )
        } != 0
        {
            return Err(Error::Host { call: "madvise" });
        }
    }
    if !region.in_file(REGION_BASE) {
        zero_held(region.block.bytes_mut())?;
        // SAFETY: the range is this mapping, which the VM does not run against now.
        if unsafe {
            madvise(
                region.block.ptr.cast(),
                region.block.len,
                MADV_FREE_REUSABLE,
            )
        } != 0
        {
            return Err(Error::Host { call: "madvise" });
        }
    }
    region.unmap_files()?;
    Ok(region)
}

/// Whether the sparse set in the sentry's block `block` names pool block `b`.
pub(super) fn is_sparse(block: &[u8], b: u64) -> bool {
    let i = (SPARSE - REGION_BASE) as usize + (b / 64) as usize * 8;
    block.get(i..i + 8).is_some_and(|w| {
        u64::from_le_bytes(w.try_into().expect("an 8-byte slice is a [u8; 8]")) & 1 << (b % 64) != 0
    })
}

/// `mincore`'s marks of a page that may hold bytes: in memory, or paged out to the compressor.
pub(super) const MINCORE_HELD: u8 = 0x1 | 0x20;

/// Zeroes the host pages of `bytes`, an anonymous mapping, that may hold bytes: those `mincore`
/// marks in memory or paged out. Any other page of an anonymous mapping is the zero
/// page at its next touch, so writing it would only fault it in. `mincore` costs about as much as
/// writing a block that is all in memory, so this is for blocks mostly untouched. `bytes` starts on
/// a host page.
pub(super) fn zero_held(bytes: &mut [u8]) -> Result<(), Error> {
    const CHUNK: usize = 128;
    let page = HOST_PAGE as usize;
    let mut marks = [0u8; CHUNK];
    for chunk in bytes.chunks_mut(CHUNK * page) {
        // SAFETY: the chunk is mapped and `marks` holds a byte for each of its pages.
        if unsafe { mincore(chunk.as_ptr().cast(), chunk.len(), marks.as_mut_ptr()) } != 0 {
            return Err(Error::Host { call: "mincore" });
        }
        for (bytes, mark) in chunk.chunks_mut(page).zip(marks) {
            if mark & MINCORE_HELD != 0 {
                bytes.fill(0);
            }
        }
    }
    Ok(())
}

/// Waits for a clearing thread. A thread that failed leaves the region's pages in the VM with no
/// host mapping under them, so the caller unmaps them from the VM before it sees the error.
pub(super) fn finish_clear<T>(handle: JoinHandle<Result<T, Error>>) -> Result<T, Error> {
    handle.join().map_err(|_| Error::Host { call: "clear" })?
}

/// Return an unused whole block. Only a successful replacement guarantees fresh zeroes.
pub(super) fn give_back(region: &Region, addr: u64, len: u64, fresh: bool) -> Result<(), Error> {
    let pool = POOL_BASE..POOL_BASE + region.pool.len as u64;
    if !pool.contains(&addr) || len != BLOCK || !addr.is_multiple_of(BLOCK) {
        return Err(Error::GuestFault {
            syndrome: 3,
            far: addr,
        });
    }
    let at = (addr - POOL_BASE) as usize;
    // SAFETY: `at + BLOCK` lies in the pool, which this mapping owns; the VM does not run now.
    let ptr = unsafe { region.pool.ptr.add(at) };
    // SAFETY: the checked block belongs to the pool. The sentry has removed its guest
    // aliases and holds the allocation lock. Replace only after unmapping from the VM.
    unsafe {
        hv("hv_vm_unmap", hv_vm_unmap(addr, BLOCK as usize))?;
        if fresh {
            let mapped = mmap(
                ptr.cast(),
                BLOCK as usize,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON | MAP_FIXED,
                -1,
                0,
            );
            if mapped.cast::<u8>() != ptr {
                return Err(Error::Host { call: "mmap" });
            }
        } else if madvise(ptr.cast(), BLOCK as usize, MADV_FREE_REUSABLE) != 0 {
            return Err(Error::Host { call: "madvise" });
        }
        hv(
            "hv_vm_map",
            hv_vm_map(ptr.cast(), addr, BLOCK as usize, HV_MEMORY_RWX),
        )?;
    }
    Ok(())
}

/// The memories the host reads the program's memory from: the region's and the image.
pub(super) fn guest<'a>(region: &'a Region, image: &'a [u8]) -> layout::Guest<'a> {
    layout::Guest {
        block: region.block.bytes(),
        pool: region.pool.bytes(),
        image,
    }
}

/// A vCPU kept with the host thread that made it.
pub(super) struct Vcpu {
    pub(super) id: u64,
    pub(super) exit: *const ExitInfo,
}

impl Vcpu {
    /// Makes a vCPU on this thread.
    pub(super) fn make() -> Option<Vcpu> {
        let mut id = 0u64;
        let mut exit: *const ExitInfo = std::ptr::null();
        // SAFETY: the vCPU is made on this thread, and only this thread runs or destroys it.
        (unsafe { hv_vcpu_create(&mut id, &mut exit, std::ptr::null_mut()) } == 0)
            .then_some(Vcpu { id, exit })
    }

    /// Destroys the vCPU, on the thread that made it.
    pub(super) fn unmake(self) {
        // SAFETY: made by `make` on this thread, and no run is in progress.
        unsafe { hv_vcpu_destroy(self.id) };
    }
}

/// The threads a world's vCPUs run besides the platform's own: at most every thread slot but 0.
pub(super) const SPARES: usize = poet_vm_linux::MAX_THREADS - 1;

/// The identity of an image, its base and its shared images, for a check that passed.
pub(super) type ImagesKey = (ImageKey, Option<ImageKey>, Vec<ImageKey>);

/// An image mapped in the VM, with the identity it was checked under.
pub(super) struct KeptImage {
    pub(super) key: ImagesKey,
    pub(super) mapping: Mapping,
    /// The image's own length, and where its base lies in the mapping and its length (ADR kpw8).
    pub(super) image_len: u64,
    pub(super) base: Option<(u64, u64)>,
    /// Where each shared image lies in the mapping, and its length, in the image's order.
    pub(super) shared: Vec<(u64, u64)>,
}

impl KeptImage {
    /// The image as poet-vm reads it, over its base and with its shared images when it has them.
    pub(super) fn image(&self) -> Result<poet_vm_image::Image<'_>, poet_vm_image::Error> {
        let bytes = self.mapping.bytes();
        let part = |(at, len): (u64, u64)| {
            poet_vm_image::Image::open_tables(&bytes[at as usize..(at + len) as usize])
        };
        let base = self.base.map(part).transpose()?;
        let shared = self
            .shared
            .iter()
            .map(|&p| part(p))
            .collect::<Result<Vec<_>, _>>()?;
        poet_vm_image::Image::open_with(&bytes[..self.image_len as usize], base.as_ref(), &shared)
    }

    /// What the sentry is told of the image's base: the image's own length, then where its base
    /// starts in the image's range and its length; zeroes but the first for an image with none.
    pub(super) fn base_words(&self) -> [u64; 3] {
        let (at, len) = self.base.unwrap_or((0, 0));
        [self.image_len, at, len]
    }
}

/// An image file open for a check: the file, its identity and its length.
pub(super) type OpenImage = (File, ImageKey, u64);

/// An image checked for a world, open, with its base and its shared images when it has them
/// (ADR kpw8).
pub(super) struct CheckedImage {
    pub(super) file: File,
    pub(super) key: ImageKey,
    pub(super) len: u64,
    pub(super) base: Option<OpenImage>,
    pub(super) shared: Vec<OpenImage>,
}

impl CheckedImage {
    /// Where the base starts in the guest's image range: after the image, on a host page.
    pub(super) fn base_at(&self) -> u64 {
        round_up(self.len, HOST_PAGE)
    }

    /// Where each shared image starts in the image's range, and its length: after the base, or
    /// the image, each on a host page.
    pub(super) fn shared_places(&self) -> Vec<(u64, u64)> {
        let mut at = match &self.base {
            None => self.base_at(),
            Some((_, _, len)) => round_up(self.base_at() + len, HOST_PAGE),
        };
        self.shared
            .iter()
            .map(|(_, _, len)| {
                let place = (at, *len);
                at = round_up(at + len, HOST_PAGE);
                place
            })
            .collect()
    }

    /// The bytes the guest sees at the image's address.
    pub(super) fn span(&self) -> u64 {
        if let Some(&(at, len)) = self.shared_places().last() {
            return at + len;
        }
        match &self.base {
            None => self.len,
            Some((_, _, len)) => self.base_at() + len,
        }
    }

    /// The identity of the image, its base and its shared images.
    pub(super) fn key(&self) -> ImagesKey {
        (
            self.key,
            self.base.as_ref().map(|b| b.1),
            self.shared.iter().map(|s| s.1).collect(),
        )
    }
}

/// What identifies an image file for a check that passed: its device, inode, size, and its
/// modification and change times. Images are renamed into place and never written in place, so a
/// new image has a new inode; a write or a `chmod` changes a change time the kernel sets itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ImageKey {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl ImageKey {
    pub(super) fn of(meta: &std::fs::Metadata) -> ImageKey {
        use std::os::unix::fs::MetadataExt;
        ImageKey {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// The key as a [`Checked`], whose words are, in order: the device, the inode, the length, the
    /// modification time's seconds and nanoseconds, and the change time's seconds and nanoseconds.
    pub(super) fn checked(&self) -> Checked {
        Checked::from_words([
            self.dev,
            self.ino,
            self.len,
            self.mtime.0 as u64,
            self.mtime.1 as u64,
            self.ctime.0 as u64,
            self.ctime.1 as u64,
        ])
    }
}

/// The most images a platform keeps checked. A platform given more starts again from none, so
/// its memory is bounded however many images it sees.
pub(super) const CHECKED_LIMIT: usize = 16;
