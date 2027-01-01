//! The file calls of a world with a layer: the program's writes go to a `poet-vm-image` layer
//! in memory the host gives, through `poet_vm_image::layer::Layer`, so this crate holds none of
//! the image formats. Every path is resolved through the layer, which shows the image beneath it,
//! and symlinks are followed here, with absolute targets taken from the world's root.
//!
//! A write that would pass the layer's budget of pages in memory changes nothing and becomes
//! [`Step::Spill`](crate::Step::Spill): the caller has the host write those pages to the layer's
//! file, then makes the same call again.

mod io;
mod mutate;
mod path;

use poet_vm_image::layer::{Layer, LayerError, LayerView, Stat};
use poet_vm_image::{Access, Kind};

use crate::inotify::IN_CLOSE_WRITE;
use crate::{FDS, Memory, PATH_MAX, Sentry, Slot, errno, flags};

pub(crate) use path::{Found, ImageTree, PathBuf, image_path, resolve_path};

/// The most bytes one `write` or `pwrite64` takes. A larger request writes this much and says so,
/// as a short write; the program writes the rest with its next call. It keeps every write well
/// inside the layer's budget of pages, so a spill always makes room for it.
pub const MAX_WRITE: usize = 1 << 20;
/// A descriptor's path that is not in the pool: the image entry's, worked out when needed.
pub(crate) const PATH_UNKNOWN: u16 = u16::MAX;

/// The memory of a world's layer, which the host gives the sentry.
pub struct LayerZone<'a> {
    /// The layer, as `poet-vm-image` lays it out: the host made it empty before the run.
    pub mem: &'a mut [u8],
    /// The data pages the layer keeps in memory before a write asks for a spill.
    pub budget: u32,
    /// The paths of open descriptors: `PATH_MAX` bytes for each of the `FDS` descriptors.
    pub paths: &'a mut [u8],
}

impl<'a> LayerZone<'a> {
    /// The bytes `paths` must hold: one path for each descriptor.
    pub const PATHS_LEN: usize = FDS * PATH_MAX;
}

/// The type bits of a mode, and the types `mknodat` names.
pub(super) const S_IFMT: u32 = 0o170_000;
pub(super) const S_IFREG: u32 = 0o100_000;
pub(super) const S_IFCHR: u32 = 0o020_000;
pub(super) const S_IFBLK: u32 = 0o060_000;
pub(super) const S_IFIFO: u32 = 0o010_000;
pub(super) const S_IFSOCK: u32 = 0o140_000;

/// What a layer call ends with, before it becomes a [`Step`](crate::Step).
pub(crate) enum Flow {
    /// An error number, positive.
    Err(i64),
    /// The layer asks for these data pages to be spilled; nothing changed.
    Spill { first: u32, count: u32 },
    /// The path an `openat` names is the FIFO of this entry number, which joins the opener to
    /// the FIFO's pipe ([`Sentry::open_fifo`]).
    Fifo(poet_vm_image::Number),
}

impl From<i64> for Flow {
    fn from(e: i64) -> Flow {
        Flow::Err(e)
    }
}

impl From<LayerError> for Flow {
    fn from(e: LayerError) -> Flow {
        match e {
            LayerError::NeedsSpill { first, count } => Flow::Spill { first, count },
            other => Flow::Err(layer_errno(other)),
        }
    }
}

/// The error number a program sees for each refusal of the layer.
pub fn layer_errno(e: LayerError) -> i64 {
    match e {
        LayerError::NotFound => errno::ENOENT,
        LayerError::Exists => errno::EEXIST,
        LayerError::NotAFolder => errno::ENOTDIR,
        LayerError::IsAFolder => errno::EISDIR,
        LayerError::NotAFile | LayerError::NotASymlink | LayerError::IntoItself => errno::EINVAL,
        LayerError::BadName => errno::EINVAL,
        LayerError::NotEmpty => errno::ENOTEMPTY,
        LayerError::CrossDevice => errno::EXDEV,
        LayerError::Full => errno::ENOSPC,
        // A spill is not an error the program sees: `Flow` turns it into a step first.
        LayerError::NeedsSpill { .. } => errno::EIO,
        LayerError::NotALayer | LayerError::Damaged | LayerError::TooSmall => errno::EIO,
    }
}

/// The type bits of `st_mode` for an entry of `kind`.
pub(crate) fn kind_bits(kind: Kind) -> u32 {
    match kind {
        Kind::File => S_IFREG,
        Kind::Folder => 0o040_000,
        Kind::Symlink => 0o120_000,
        Kind::Fifo => S_IFIFO,
        Kind::Socket => S_IFSOCK,
    }
}

/// The `d_type` of a `linux_dirent64` for an entry of `kind`.
pub(crate) fn d_type(kind: Kind) -> u8 {
    match kind {
        Kind::File => 8,
        Kind::Folder => 4,
        Kind::Symlink => 10,
        Kind::Fifo => 1,
        Kind::Socket => 12,
    }
}

/// How `openat` of a node answers, as Linux does: a socket is `ENXIO`; a FIFO, entry `number`,
/// joins its pipe ([`Flow::Fifo`]).
pub(crate) fn open_node(kind: Kind, number: poet_vm_image::Number) -> Option<Result<(), Flow>> {
    match kind {
        Kind::Socket => Some(Err(Flow::Err(errno::ENXIO))),
        Kind::Fifo => Some(Err(Flow::Fifo(number))),
        _ => None,
    }
}

/// `openat`'s flags this module reads, beyond those in `flags`.
pub(super) mod open {
    pub const EXCL: u64 = 0o200;
    /// `O_NOFOLLOW` on aarch64 (`asm/fcntl.h`, differs from x86_64's `0o400000`).
    pub const NOFOLLOW: u64 = 0o100000;
}

/// `AT_REMOVEDIR` for `unlinkat`.
pub(super) const AT_REMOVEDIR: u64 = 0x200;
/// `RENAME_NOREPLACE` for `renameat2`.
pub(super) const RENAME_NOREPLACE: u64 = 1;
/// `utimensat`'s special nanosecond values.
pub(super) const UTIME_NOW: i64 = (1 << 30) - 1;
pub(super) const UTIME_OMIT: i64 = (1 << 30) - 2;

/// Hidden prefix used to keep an unlinked regular file alive while open descriptors reference it.
pub(super) const UNLINKED_PREFIX: &[u8] = b".poet-vm-unlinked-";

pub(super) fn is_unlinked_path(path: &[u8]) -> bool {
    let base = match path.iter().rposition(|&b| b == b'/') {
        Some(slash) => &path[slash + 1..],
        None => path,
    };
    base.starts_with(UNLINKED_PREFIX)
}

pub(super) fn write_hex_u64(dst: &mut [u8], mut val: u64) -> usize {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut tmp = [0u8; 16];
    let mut n = 0;
    loop {
        tmp[n] = HEX[(val & 0xf) as usize];
        n += 1;
        val >>= 4;
        if val == 0 {
            break;
        }
    }
    for i in 0..n {
        dst[i] = tmp[n - 1 - i];
    }
    n
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Gives the sentry a layer for the program's writes: an empty one, or one an earlier run
    /// wrote. Without one, the world is read-only and every write is `EROFS`.
    pub fn with_layer(mut self, zone: LayerZone<'a>) -> Sentry<'a, M> {
        self.attach_layer(zone);
        self
    }

    /// [`Sentry::with_layer`] for a sentry already in its place, so a caller with little stack
    /// does not move it.
    pub fn attach_layer(&mut self, zone: LayerZone<'a>) {
        // A layer an earlier run wrote holds changes already: the reads go through it from the
        // start, as after a first change.
        let rows = Layer::reopen(&mut *zone.mem, &self.image, zone.budget)
            .map(|l| l.used_tables()[0].1)
            .unwrap_or(0);
        if rows > 0 {
            self.changes = 1;
        }
        self.layer = Some(zone);
    }

    /// Runs `f` on the layer's memory and the image, as the host does to spill. Gives
    /// `None` for a world without a layer. For fakes and tests: a platform's host reaches the
    /// layer's memory through its own mapping.
    pub fn with_layer_memory<R>(
        &mut self,
        f: impl FnOnce(&mut [u8], &poet_vm_image::Image<'a>) -> R,
    ) -> Option<R> {
        let zone = self.layer.as_mut()?;
        Some(f(zone.mem, &self.image))
    }

    /// Whether the world writes a layer.
    pub fn has_layer(&self) -> bool {
        self.layer.is_some()
    }

    /// The world's wall clock now, in nanoseconds since the Unix epoch.
    pub(crate) fn clock_ns(&self) -> i64 {
        let clock = self.clock;
        let ticks = self.now.saturating_sub(clock.start);
        // At 24 MHz a tick is exactly 125/3 ns. Keep ordinary reads in one
        // register and round only once, as in the wide conversion below.
        if clock.frequency == 24_000_000
            && let Some(n) = ticks.checked_mul(125)
        {
            return clock.epoch_ns.saturating_add((n / 3) as i64);
        }
        let ns = u128::from(ticks) * 1_000_000_000 / u128::from(clock.frequency.max(1));
        clock
            .epoch_ns
            .saturating_add(ns.min(i64::MAX as u128) as i64)
    }

    pub(crate) fn view(&self) -> Result<LayerView<'_, '_, 'a>, i64> {
        let zone = self.layer.as_ref().ok_or(errno::EROFS)?;
        LayerView::open(zone.mem, &self.image).map_err(|_| errno::EIO)
    }

    /// The image's own bytes for the file at `path`, when the layer has written none of them,
    /// so a mapping can use them in place of a copy.
    pub(crate) fn find_image_bytes_at(&self, path: &[u8]) -> Result<Option<&'a [u8]>, i64> {
        self.view()?.find_image_bytes(path).map_err(layer_errno)
    }

    /// What `path` is through the layer, if it is anything.
    pub(crate) fn layer_stat(&self, path: &[u8]) -> Option<Stat> {
        self.view().ok()?.stat(path).ok()
    }

    /// A change of `path` for inotify, its number and kind read from the layer now.
    pub(super) fn notify_path(&mut self, path: &[u8], child: u32, own: u32) {
        if !self.watching() {
            return;
        }
        if let Some(st) = self.layer_stat(path) {
            self.notify(path, st.number, st.kind == Kind::Folder, child, own, 0);
        }
    }

    /// The last close of description `d`, opened to write, of the file `number` at a path of
    /// `len` bytes.
    pub(crate) fn notify_closed_write(
        &mut self,
        d: usize,
        len: u16,
        number: poet_vm_image::Number,
    ) {
        let mut path = PathBuf::root();
        if len != PATH_UNKNOWN && self.desc_path(d, len, &mut path).is_ok() {
            let p = path.as_bytes();
            self.notify(p, number, false, IN_CLOSE_WRITE, IN_CLOSE_WRITE, 0);
        }
    }

    /// Runs `f` on the layer, as `poet-vm-image`'s `Layer` over the zone's memory, and counts a
    /// change.
    pub(super) fn change<R>(
        &mut self,
        at: &[u8],
        f: impl FnOnce(&mut Layer<'_, '_, 'a>) -> Result<R, LayerError>,
    ) -> Result<R, Flow> {
        self.writable(at)?;
        let zone = self.layer.as_mut().ok_or(Flow::Err(errno::EROFS))?;
        let mut layer =
            Layer::reopen(zone.mem, &self.image, zone.budget).map_err(|_| Flow::Err(errno::EIO))?;
        let r = f(&mut layer)?;
        self.changes += 1;
        Ok(r)
    }

    /// `EROFS` when `path` is at or under a path that takes no write (ADR rncn).
    pub(super) fn writable(&self, path: &[u8]) -> Result<(), Flow> {
        match crate::read_only::covers(self.read_only, path) {
            true => Err(Flow::Err(errno::EROFS)),
            false => Ok(()),
        }
    }

    /// The path an open descriptor names, from the pool, or from the image for one opened while
    /// the layer had no change, into `out`.
    fn slot_path(&self, fd: u64, len: u16, out: &mut PathBuf) -> Result<(), i64> {
        if len == PATH_UNKNOWN {
            let Ok(Slot::Node { number, .. }) = self.slot(fd) else {
                return Err(errno::EBADF);
            };
            return image_path(&self.image, number, out);
        }
        let desc = self.desc_index(fd).ok_or(errno::EBADF)?;
        self.desc_path(desc, len, out)
    }

    /// The path of the description `desc`, `len` bytes, from the pool. The path is kept at its
    /// description's place, so every duplicate finds it.
    pub(crate) fn desc_path(&self, desc: usize, len: u16, out: &mut PathBuf) -> Result<(), i64> {
        let zone = self.layer.as_ref().ok_or(errno::EBADF)?;
        let at = desc * PATH_MAX;
        out.set(&zone.paths[at..at + len as usize])
    }

    /// The folder `dirfd` names, as a path into `out`: the working folder for `AT_FDCWD`.
    fn base_path(&self, dirfd: u64, out: &mut PathBuf) -> Result<(), i64> {
        if dirfd == flags::AT_FDCWD {
            return self.cwd_path(out);
        }
        match self.slot(dirfd)? {
            Slot::Node {
                path, folder: true, ..
            } => self.slot_path(dirfd, path, out),
            _ => Err(errno::ENOTDIR),
        }
    }

    /// Records `stat` in the read set when it names an entry of the image.
    pub(crate) fn record(&self, access: Access, stat: &Stat) {
        if stat.number < self.image.number_space() {
            self.reads.record(access, stat.number);
        }
    }

    /// Resolves the program's path at `addr` from `dirfd` through the layer, into `out`: `.`,
    /// `..` and symlinks are followed, a symlink in the last name only when `follow` says so.
    pub(super) fn lookup_in_layer(
        &self,
        dirfd: u64,
        addr: u64,
        follow: bool,
        out: &mut PathBuf,
    ) -> Result<Found, i64> {
        let raw = self.path(addr)?;
        self.lookup_raw_in_layer(dirfd, raw, follow, out)
    }

    /// Resolves `raw` from `dirfd` through the layer, into `out`, as `lookup_in_layer` does for a
    /// path in the program's memory.
    pub(crate) fn lookup_raw_in_layer(
        &self,
        dirfd: u64,
        raw: &[u8],
        follow: bool,
        out: &mut PathBuf,
    ) -> Result<Found, i64> {
        if raw.is_empty() {
            return Err(errno::ENOENT);
        }
        // Linux ignores `dirfd` when `raw` is absolute.
        if raw.starts_with(b"/") {
            out.clear();
        } else {
            self.base_path(dirfd, out)?;
        }
        let view = self.view()?;
        resolve_path(
            &view,
            raw,
            follow,
            out,
            &|st| self.record(Access::Stat, st),
            &|p| self.reads.record_miss(&[p]),
        )
    }

    /// The slot of `fd`, with the path it names into `out`.
    pub(crate) fn node(&self, fd: u64, out: &mut PathBuf) -> Result<Slot, i64> {
        let slot = self.slot(fd)?;
        match slot {
            Slot::Node { path, .. } => {
                self.slot_path(fd, path, out)?;
                Ok(slot)
            }
            _ => Err(errno::EBADF),
        }
    }

    /// Whether `fd` names a file or a folder of the world.
    pub(crate) fn is_node(&self, fd: u64) -> bool {
        matches!(self.slot(fd), Ok(Slot::Node { .. }))
    }

    /// The size of the file `fd` names now, through the layer.
    pub(crate) fn node_size(&self, fd: u64) -> Result<u64, i64> {
        let mut path = PathBuf::root();
        self.node(fd, &mut path)?;
        self.view()?
            .stat(path.as_bytes())
            .map(|st| st.size)
            .map_err(layer_errno)
    }
}
