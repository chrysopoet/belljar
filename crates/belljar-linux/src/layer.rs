//! The file calls of a world with a layer: the program's writes go to a carboy layer
//! in memory the host gives, through carboy's own `Layer`, so this crate holds none of carboy's
//! formats. Every path is resolved through the layer, which shows the image beneath it, and
//! symlinks are followed here, with absolute targets taken from the world's root.
//!
//! A write that would pass the layer's budget of pages in memory changes nothing and becomes
//! [`Step::Spill`](crate::Step::Spill): the caller has the host write those pages to the layer's
//! file, then makes the same call again.

use belljar_image::layer::{Layer, LayerError, LayerView, Stat};
use belljar_image::{Access, Kind};

use crate::inotify::{
    IN_ATTRIB, IN_CLOSE_WRITE, IN_CREATE, IN_DELETE, IN_DELETE_SELF, IN_MODIFY, IN_MOVE_SELF,
    IN_MOVED_FROM, IN_MOVED_TO,
};
use crate::{FDS, Memory, PATH_MAX, STAT_SIZE, Sentry, Slot, errno, flags, put_u32, put_u64};

/// The most bytes one `write` or `pwrite64` takes. A larger request writes this much and says so,
/// as a short write; the program writes the rest with its next call. It keeps every write well
/// inside the layer's budget of pages, so a spill always makes room for it.
pub const MAX_WRITE: usize = 1 << 20;
/// Symlinks followed in one resolution before it gives `ELOOP`, as on Linux.
const MAX_LINKS: u32 = 40;
/// The longest name in a path, as on Linux.
const NAME_MAX: usize = 255;
/// A descriptor's path that is not in the pool: the image entry's, worked out when needed.
pub(crate) const PATH_UNKNOWN: u16 = u16::MAX;

/// The memory of a world's layer, which the host gives the sentry.
pub struct LayerZone<'a> {
    /// The layer, as carboy lays it out: the host made it empty with carboy before the run.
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
const S_IFMT: u32 = 0o170_000;
const S_IFREG: u32 = 0o100_000;
const S_IFCHR: u32 = 0o020_000;
const S_IFBLK: u32 = 0o060_000;
const S_IFIFO: u32 = 0o010_000;
const S_IFSOCK: u32 = 0o140_000;

/// What a layer call ends with, before it becomes a [`Step`](crate::Step).
pub(crate) enum Flow {
    /// An error number, positive.
    Err(i64),
    /// The layer asks for these data pages to be spilled; nothing changed.
    Spill { first: u32, count: u32 },
    /// The path an `openat` names is the FIFO of this entry number, which joins the opener to
    /// the FIFO's pipe ([`Sentry::open_fifo`]).
    Fifo(belljar_image::Number),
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

/// A path on the sentry's stack: relative to the world's root, normalised, with no leading `/`.
/// The root is the empty path. It is 4 KiB, so it is filled where its owner keeps it and never
/// moved: every function that makes a path takes `&mut PathBuf`.
pub(crate) struct PathBuf {
    /// Only the first `n` bytes are written; the rest is never read, so it is not cleared.
    b: core::mem::MaybeUninit<[u8; PATH_MAX]>,
    n: usize,
}

impl PathBuf {
    #[inline(always)]
    pub(crate) fn root() -> PathBuf {
        PathBuf {
            b: core::mem::MaybeUninit::uninit(),
            n: 0,
        }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the buffer is PATH_MAX bytes; only `[..n]` is read, and it was written first.
        // `u8` has no invalid values, and nothing reads past `n`.
        unsafe { core::slice::from_raw_parts_mut(self.b.as_mut_ptr().cast::<u8>(), PATH_MAX) }
    }

    /// Makes the path the root.
    pub(crate) fn clear(&mut self) {
        self.n = 0;
    }

    /// Makes the path a copy of `bytes`, as given: not normalised.
    pub(crate) fn set(&mut self, bytes: &[u8]) -> Result<(), i64> {
        self.n = 0;
        self.append(bytes)
    }

    /// Replaces the bytes before `pos` with `head`: what follows `pos` moves to after `head`.
    fn splice(&mut self, pos: usize, head: &[u8]) -> Result<(), i64> {
        let tail = self.n - pos;
        let end = head.len() + tail;
        if end >= PATH_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        let b = self.bytes_mut();
        b.copy_within(pos..pos + tail, head.len());
        b[..head.len()].copy_from_slice(head);
        self.n = end;
        Ok(())
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        // SAFETY: the first `n` bytes were written by `append`.
        unsafe { core::slice::from_raw_parts(self.b.as_ptr().cast::<u8>(), self.n) }
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), i64> {
        let end = self.n + bytes.len();
        if end >= PATH_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        let n = self.n;
        self.bytes_mut()[n..end].copy_from_slice(bytes);
        self.n = end;
        Ok(())
    }

    /// Adds a name at the end.
    fn push(&mut self, name: &[u8]) -> Result<(), i64> {
        if self.n > 0 {
            self.append(b"/")?;
        }
        self.append(name)
    }

    /// Takes the last name off; the root stays the root.
    fn pop(&mut self) {
        self.n = self
            .as_bytes()
            .iter()
            .rposition(|&c| c == b'/')
            .unwrap_or(0);
    }
}

/// What a resolution found; its path is in the buffer the caller gave.
pub(crate) struct Found {
    /// What the path is, or `None` when only its last name is missing: its folder exists.
    pub(crate) stat: Option<Stat>,
    /// Whether the path the program gave ended with `/`.
    pub(crate) trailing: bool,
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
pub(crate) fn open_node(kind: Kind, number: belljar_image::Number) -> Option<Result<(), Flow>> {
    match kind {
        Kind::Socket => Some(Err(Flow::Err(errno::ENXIO))),
        Kind::Fifo => Some(Err(Flow::Fifo(number))),
        _ => None,
    }
}

/// `openat`'s flags this module reads, beyond those in `flags`.
mod open {
    pub const EXCL: u64 = 0o200;
    /// `O_NOFOLLOW` on aarch64 (`asm/fcntl.h`, differs from x86_64's `0o400000`).
    pub const NOFOLLOW: u64 = 0o100000;
}

/// `AT_REMOVEDIR` for `unlinkat`.
const AT_REMOVEDIR: u64 = 0x200;
/// `RENAME_NOREPLACE` for `renameat2`.
const RENAME_NOREPLACE: u64 = 1;
/// `utimensat`'s special nanosecond values.
const UTIME_NOW: i64 = (1 << 30) - 1;
const UTIME_OMIT: i64 = (1 << 30) - 2;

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
        f: impl FnOnce(&mut [u8], &belljar_image::Image<'a>) -> R,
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
    fn notify_path(&mut self, path: &[u8], child: u32, own: u32) {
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
        number: belljar_image::Number,
    ) {
        let mut path = PathBuf::root();
        if len != PATH_UNKNOWN && self.desc_path(d, len, &mut path).is_ok() {
            let p = path.as_bytes();
            self.notify(p, number, false, IN_CLOSE_WRITE, IN_CLOSE_WRITE, 0);
        }
    }

    /// Runs `f` on the layer, as carboy's `Layer` over the zone's memory, and counts a change.
    fn change<R>(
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
    fn writable(&self, path: &[u8]) -> Result<(), Flow> {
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
    fn lookup_in_layer(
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

    /// `openat` to read while the layer has no change: the sealed world's lookup, by number, so a
    /// read-only start costs what a sealed one does. The path is worked out only if a change
    /// comes later and the descriptor needs it.
    pub(crate) fn l_open_image(&mut self, dirfd: u64, addr: u64, oflags: u64) -> Result<i64, Flow> {
        let result = (|| -> Result<(usize, Slot), Flow> {
            let path = self.path(addr)?;
            let from = self.base_for(dirfd, path)?;
            let last = if oflags & open::NOFOLLOW != 0 {
                belljar_image::Last::NoFollow
            } else {
                belljar_image::Last::Follow
            };
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Open, entry.number());
            let folder = match entry.kind() {
                Kind::Folder => true,
                Kind::Symlink => return Err(Flow::Err(errno::ELOOP)),
                _ if oflags & flags::DIRECTORY != 0 => return Err(Flow::Err(errno::ENOTDIR)),
                kind => {
                    if let Some(Err(flow)) = open_node(kind, entry.number()) {
                        return Err(flow);
                    }
                    false
                }
            };
            if !folder {
                // The lookup has the entry: its bytes are kept for the reads that follow.
                self.file = (
                    entry.number(),
                    self.image.content(&entry).map_err(|_| errno::EIO)?,
                );
            }
            Ok((
                0,
                Slot::Node {
                    path: PATH_UNKNOWN,
                    number: entry.number(),
                    folder,
                    read: true,
                    write: false,
                    append: false,
                    image: !folder,
                    offset: 0,
                },
            ))
        })();
        let (_, slot) = result?;
        Ok(self.install(slot)? as i64)
    }

    /// `getdents64` while the layer has no change: the image's listing, by number.
    pub(crate) fn l_getdents_image(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        let (number, position) = match self.slot(fd) {
            Ok(Slot::Node {
                folder: true,
                number,
                offset,
                ..
            }) => (number, offset),
            Ok(_) => return -errno::ENOTDIR,
            Err(e) => return -e,
        };
        let (answer, position) = self.list_image(number, position, buf, count);
        if let Some(Slot::Node { offset, .. }) = self.slot_mut(fd) {
            *offset = position;
        }
        answer
    }

    pub(crate) fn l_openat(
        &mut self,
        dirfd: u64,
        addr: u64,
        oflags: u64,
        mode: u64,
    ) -> Result<i64, Flow> {
        let (read, write) = match oflags & flags::ACCMODE {
            0 => (true, false),
            1 => (false, true),
            2 => (true, true),
            _ => return Err(Flow::Err(errno::EINVAL)),
        };
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(dirfd, addr, oflags & open::NOFOLLOW == 0, &mut path)?;
        let (fd, desc) = self.reserve(0)?;
        let now = self.clock_ns();
        let stat = match found.stat {
            Some(st) => {
                if oflags & flags::CREAT != 0 && oflags & open::EXCL != 0 {
                    return Err(Flow::Err(errno::EEXIST));
                }
                match st.kind {
                    Kind::Symlink => return Err(Flow::Err(errno::ELOOP)),
                    Kind::Folder if write => return Err(Flow::Err(errno::EISDIR)),
                    Kind::Folder => {}
                    _ if oflags & flags::DIRECTORY != 0 => {
                        return Err(Flow::Err(errno::ENOTDIR));
                    }
                    kind => {
                        if let Some(Err(flow)) = open_node(kind, st.number) {
                            return Err(flow);
                        }
                    }
                }
                if write {
                    self.writable(path.as_bytes())?;
                }
                if write && st.kind == Kind::File && oflags & flags::TRUNC != 0 && st.size != 0 {
                    let p = path.as_bytes();
                    self.change(p, |l| l.truncate(p, 0, now))?;
                    self.notify(p, st.number, false, IN_MODIFY, IN_MODIFY, 0);
                    self.view()?.stat(p).map_err(layer_errno)?
                } else {
                    st
                }
            }
            None => {
                if oflags & flags::CREAT == 0 {
                    return Err(Flow::Err(errno::ENOENT));
                }
                if found.trailing || oflags & flags::DIRECTORY != 0 {
                    return Err(Flow::Err(errno::EISDIR));
                }
                let p = path.as_bytes();
                let perm = (mode as u32) & 0o7777 & !self.umask;
                self.change(p, |l| l.create_file(p, perm, now))?;
                let st = self.view()?.stat(p).map_err(layer_errno)?;
                self.notify(p, st.number, false, IN_CREATE, 0, 0);
                st
            }
        };
        self.record(Access::Open, &stat);
        // The image's bytes, for reads while the layer is still empty.
        let image =
            self.changes == 0 && stat.kind == Kind::File && self.image_bytes(stat.number).is_ok();
        let p = path.as_bytes();
        let zone = self.layer.as_mut().ok_or(Flow::Err(errno::EROFS))?;
        zone.paths[desc * PATH_MAX..desc * PATH_MAX + p.len()].copy_from_slice(p);
        self.place(
            fd,
            desc,
            Slot::Node {
                path: p.len() as u16,
                number: stat.number,
                folder: stat.kind == Kind::Folder,
                read,
                write,
                append: oflags & flags::APPEND != 0,
                image,
                offset: 0,
            },
        );
        Ok(fd as i64)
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

    /// Reads `count` bytes at `offset` of the file `fd` names into `buf`; gives the bytes read.
    fn read_node(&mut self, fd: u64, buf: u64, count: u64, at: Option<u64>) -> Result<i64, i64> {
        let slot = self.slot(fd)?;
        let Slot::Node {
            number,
            folder,
            read,
            offset,
            image,
            ..
        } = slot
        else {
            return Err(errno::EBADF);
        };
        if folder {
            return Err(errno::EISDIR);
        }
        if !read {
            return Err(errno::EBADF);
        }
        let from = at.unwrap_or(offset);
        let n = match image && self.changes == 0 {
            true => {
                let data = self.file_bytes(number)?;
                let start = usize::try_from(from).unwrap_or(usize::MAX).min(data.len());
                let n = (data.len() - start).min(usize::try_from(count).unwrap_or(usize::MAX));
                let out = self.mem.bytes_mut(buf, n).ok_or(errno::EFAULT)?;
                out.copy_from_slice(&data[start..start + n]);
                n
            }
            false => {
                let mut path = PathBuf::root();
                self.node(fd, &mut path)?;
                let zone = self.layer.as_ref().ok_or(errno::EBADF)?;
                let view = LayerView::open(zone.mem, &self.image).map_err(|_| errno::EIO)?;
                let count = usize::try_from(count).unwrap_or(usize::MAX);
                // One lookup when the whole buffer is the program's, as it nearly always is; a
                // buffer that is not is valid for the bytes the file still has, so its size is
                // asked first.
                let out = match self.mem.bytes_mut(buf, count) {
                    Some(out) => out,
                    None => {
                        let size = view.stat(path.as_bytes()).map_err(layer_errno)?.size;
                        let n = (size.saturating_sub(from) as usize).min(count);
                        self.mem.bytes_mut(buf, n).ok_or(errno::EFAULT)?
                    }
                };
                let n = view
                    .read_at(path.as_bytes(), from, out)
                    .map_err(layer_errno)?;
                if let Ok(Slot::Node { number, .. }) = self.slot(fd)
                    && number < self.image.number_space()
                {
                    self.reads.record(Access::Read, number);
                }
                n
            }
        };
        if at.is_none()
            && let Some(Slot::Node { offset, .. }) = self.slot_mut(fd)
        {
            *offset = from + n as u64;
        }
        if let (true, Ok(Slot::Node { number, .. })) = (image, self.slot(fd)) {
            self.reads.record(Access::Read, number);
        }
        Ok(n as i64)
    }

    pub(crate) fn l_read(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        self.read_node(fd, buf, count, None).unwrap_or_else(|e| -e)
    }

    pub(crate) fn l_pread(&mut self, fd: u64, buf: u64, count: u64, at: u64) -> i64 {
        if (at as i64) < 0 {
            return -errno::EINVAL;
        }
        self.read_node(fd, buf, count, Some(at))
            .unwrap_or_else(|e| -e)
    }

    /// Writes up to `count` bytes from `buf` to the file `fd` names, at `at` or its offset.
    pub(crate) fn write_node(
        &mut self,
        fd: u64,
        buf: u64,
        count: u64,
        at: Option<u64>,
    ) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        let slot = self.node(fd, &mut path)?;
        let Slot::Node {
            folder,
            write,
            append,
            offset,
            number,
            ..
        } = slot
        else {
            return Err(Flow::Err(errno::EBADF));
        };
        if folder {
            return Err(Flow::Err(errno::EISDIR));
        }
        if !write {
            return Err(Flow::Err(errno::EBADF));
        }
        let n = usize::try_from(count).unwrap_or(usize::MAX).min(MAX_WRITE);
        let from = match at {
            Some(at) => at,
            None if append => {
                self.view()?
                    .stat(path.as_bytes())
                    .map_err(layer_errno)?
                    .size
            }
            None => offset,
        };
        if n == 0 {
            return Ok(0);
        }
        let now = self.clock_ns();
        let zone = self.layer.as_mut().ok_or(Flow::Err(errno::EROFS))?;
        let data = self.mem.bytes(buf, n).ok_or(Flow::Err(errno::EFAULT))?;
        let mut layer =
            Layer::reopen(zone.mem, &self.image, zone.budget).map_err(|_| Flow::Err(errno::EIO))?;
        layer.write(path.as_bytes(), from, data, now)?;
        self.changes += 1;
        self.notify(path.as_bytes(), number, false, IN_MODIFY, IN_MODIFY, 0);
        if at.is_none()
            && let Some(Slot::Node { offset, .. }) = self.slot_mut(fd)
        {
            *offset = from + n as u64;
        }
        Ok(n as i64)
    }

    /// Whether `fd` names a file or a folder of the world.
    pub(crate) fn is_node(&self, fd: u64) -> bool {
        matches!(self.slot(fd), Ok(Slot::Node { .. }))
    }

    /// Writes the pieces of the vector `iov` (`count` pairs of base and length) to the file `fd`
    /// names, at `at` or at its offset, as one write: each piece goes where the last ended, and a
    /// short piece ends the write. A spill asked before any byte is written is the call's, and it
    /// is made again with nothing changed; an error or a spill after some bytes are written gives
    /// the bytes written, a short write. The offset moves once, at the end.
    pub(crate) fn write_vector(
        &mut self,
        fd: u64,
        iov: u64,
        count: u64,
        at: Option<u64>,
    ) -> Result<i64, Flow> {
        if count > crate::pipe::UIO_MAXIOV {
            return Err(Flow::Err(errno::EINVAL));
        }
        let mut path = PathBuf::root();
        let Slot::Node { append, offset, .. } = self.node(fd, &mut path).map_err(Flow::Err)? else {
            return Err(Flow::Err(errno::EBADF));
        };
        let start = match at {
            Some(at) => at,
            None if append => self.node_size(fd).map_err(Flow::Err)?,
            None => offset,
        };
        let mut done = 0u64;
        for i in 0..count {
            let Some(pair) = self.mem.bytes(iov + i * 16, 16) else {
                return if done > 0 {
                    Ok(done as i64)
                } else {
                    Err(Flow::Err(errno::EFAULT))
                };
            };
            let base = u64::from_le_bytes(pair[..8].try_into().unwrap_or_default());
            let len = u64::from_le_bytes(pair[8..].try_into().unwrap_or_default());
            if len == 0 {
                continue;
            }
            match self.write_node(fd, base, len, Some(start + done)) {
                Ok(n) => {
                    done += n as u64;
                    if (n as u64) < len {
                        break;
                    }
                }
                // Bytes are written: a later piece's error, or its spill, makes the write short,
                // and the program writes the rest. Made again after a spill, the call would
                // write its first pieces over pages already spilled, and spill again.
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        if at.is_none()
            && let Some(Slot::Node { offset, .. }) = self.slot_mut(fd)
        {
            *offset = start + done;
        }
        Ok(done as i64)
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

    pub(crate) fn l_lseek(&mut self, fd: u64, off: i64, whence: u64) -> i64 {
        let mut path = PathBuf::root();
        let slot = match self.node(fd, &mut path) {
            Ok(x) => x,
            Err(e) => return -e,
        };
        let Slot::Node { folder, offset, .. } = slot else {
            return -errno::EBADF;
        };
        let base = match whence {
            flags::SEEK_SET => 0i64,
            flags::SEEK_CUR => offset as i64,
            flags::SEEK_END => match self
                .view()
                .and_then(|v| v.stat(path.as_bytes()).map_err(layer_errno))
            {
                Ok(st) => st.size as i64,
                Err(e) => return -e,
            },
            _ => return -errno::EINVAL,
        };
        if folder && !(whence == flags::SEEK_SET && off == 0) {
            return -errno::EINVAL;
        }
        match base.checked_add(off) {
            Some(next) if next >= 0 => {
                if let Some(Slot::Node { offset, .. }) = self.slot_mut(fd) {
                    *offset = next as u64;
                }
                next
            }
            _ => -errno::EINVAL,
        }
    }

    pub(crate) fn l_getdents(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        let mut path = PathBuf::root();
        let slot = match self.node(fd, &mut path) {
            Ok(x) => x,
            Err(e) => return -e,
        };
        let Slot::Node {
            folder: true,
            offset: position,
            ..
        } = slot
        else {
            return -errno::ENOTDIR;
        };
        let Some(zone) = self.layer.as_ref() else {
            return -errno::EBADF;
        };
        let Ok(view) = LayerView::open(zone.mem, &self.image) else {
            return -errno::EIO;
        };
        let here = match view.stat(path.as_bytes()) {
            Ok(st) => st,
            Err(e) => return -layer_errno(e),
        };
        let here_len = path.n;
        path.pop();
        let parent = view
            .stat(path.as_bytes())
            .map(|s| s.number)
            .unwrap_or(here.number);
        path.n = here_len;
        let count = count as usize;
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return -errno::EFAULT;
        };
        let mut written = 0usize;
        let mut pos = position;
        let mut full = false;
        let mut emit = |name: &[u8], ino: u64, kind: Kind, at: u64| -> bool {
            if full || at < pos {
                return !full;
            }
            let len = crate::dirent_len(name.len());
            if written + len > count {
                full = true;
                return false;
            }
            crate::write_dirent_kind(
                &mut out[written..written + len],
                ino,
                at,
                name,
                d_type(kind),
                len,
            );
            written += len;
            pos = at + 1;
            true
        };
        let more = emit(b".", u64::from(here.number), Kind::Folder, 0)
            && emit(b"..", u64::from(parent), Kind::Folder, 1);
        let mut i = 2u64;
        let mut listed = Ok(());
        if more {
            listed = view.list(path.as_bytes(), &mut |name, st| {
                if name.starts_with(UNLINKED_PREFIX) {
                    return;
                }
                emit(name, u64::from(st.number), st.kind, i);
                i += 1;
            });
        }
        if let Err(e) = listed {
            return -layer_errno(e);
        }
        if full && written == 0 {
            return -errno::EINVAL;
        }
        if let Some(Slot::Node { offset, .. }) = self.slot_mut(fd) {
            *offset = pos;
        }
        written as i64
    }

    /// Writes `struct stat` for a layer's `stat` at `buf`.
    pub(crate) fn write_layer_stat(&mut self, st: &Stat, buf: u64) -> i64 {
        self.write_layer_stat_nlink(st, buf, 1)
    }

    fn write_layer_stat_nlink(&mut self, st: &Stat, buf: u64, nlink: u32) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, 1);
        put_u64(out, 8, u64::from(st.number));
        put_u32(out, 16, kind_bits(st.kind) | (st.mode & 0o7777));
        put_u32(out, 20, nlink);
        put_u64(out, 48, st.size);
        put_u32(out, 56, 4096);
        put_u64(out, 64, st.size.div_ceil(512));
        let (secs, nanos) = (
            st.modified.div_euclid(1_000_000_000),
            st.modified.rem_euclid(1_000_000_000),
        );
        for at in [72, 88, 104] {
            put_u64(out, at, secs as u64);
            put_u64(out, at + 8, nanos as u64);
        }
        0
    }

    pub(crate) fn l_fstat(&mut self, fd: u64, buf: u64) -> i64 {
        let mut path = PathBuf::root();
        let st = match self
            .node(fd, &mut path)
            .and_then(|_| self.view()?.stat(path.as_bytes()).map_err(layer_errno))
        {
            Ok(st) => st,
            Err(e) => return -e,
        };
        let nlink = if is_unlinked_path(path.as_bytes()) {
            0
        } else {
            1
        };
        self.write_layer_stat_nlink(&st, buf, nlink)
    }

    pub(crate) fn l_newfstatat(&mut self, dirfd: u64, addr: u64, buf: u64, at_flags: u64) -> i64 {
        let follow = at_flags & flags::AT_SYMLINK_NOFOLLOW == 0;
        let mut path = PathBuf::root();
        match self.lookup_in_layer(dirfd, addr, follow, &mut path) {
            Ok(Found { stat: Some(st), .. }) => self.write_layer_stat(&st, buf),
            Ok(Found { stat: None, .. }) => -errno::ENOENT,
            Err(e) => -e,
        }
    }

    /// `faccessat` through the layer: what the path is now, for uid 0.
    pub(crate) fn l_faccessat(&mut self, dirfd: u64, addr: u64, mode: u64, at_flags: u64) -> i64 {
        if mode & !7 != 0 {
            return -errno::EINVAL;
        }
        let follow = at_flags & flags::AT_SYMLINK_NOFOLLOW == 0;
        let mut path = PathBuf::root();
        match self.lookup_in_layer(dirfd, addr, follow, &mut path) {
            Ok(Found { stat: Some(st), .. }) => {
                let sealed = crate::read_only::covers(self.read_only, path.as_bytes());
                crate::access_answer(st.kind, st.mode, mode, sealed)
            }
            Ok(Found { stat: None, .. }) => -errno::ENOENT,
            Err(e) => -e,
        }
    }

    /// `statfs` through the layer: the world's one file system, when the path exists now.
    pub(crate) fn l_statfs(&mut self, addr: u64, buf: u64) -> i64 {
        let mut path = PathBuf::root();
        match self.lookup_in_layer(flags::AT_FDCWD, addr, true, &mut path) {
            Ok(Found { stat: Some(_), .. }) => {
                let sealed = crate::read_only::covers(self.read_only, path.as_bytes());
                self.write_statfs(buf, sealed)
            }
            Ok(Found { stat: None, .. }) => -errno::ENOENT,
            Err(e) => -e,
        }
    }

    pub(crate) fn l_mkdirat(&mut self, dirfd: u64, addr: u64, mode: u64) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(dirfd, addr, false, &mut path)?;
        if found.stat.is_some() {
            return Err(Flow::Err(errno::EEXIST));
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        let perm = (mode as u32) & 0o7777 & !self.umask;
        self.change(p, |l| l.mkdir(p, perm, now))?;
        self.notify_path(p, IN_CREATE, 0);
        Ok(0)
    }

    /// `mknodat` as Linux answers a process without `CAP_MKNOD`, such as root in a user
    /// namespace: a regular file is made empty, a FIFO and a socket node are made with no data,
    /// and a device is `EPERM`, after the path is found free.
    pub(crate) fn l_mknodat(&mut self, dirfd: u64, addr: u64, mode: u64) -> Result<i64, Flow> {
        let kind = (mode as u32) & S_IFMT;
        if !matches!(kind, 0 | S_IFREG | S_IFCHR | S_IFBLK | S_IFIFO | S_IFSOCK) {
            return Err(Flow::Err(errno::EINVAL));
        }
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(dirfd, addr, false, &mut path)?;
        if found.stat.is_some() {
            return Err(Flow::Err(errno::EEXIST));
        }
        if matches!(kind, S_IFCHR | S_IFBLK) {
            return Err(Flow::Err(errno::EPERM));
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        let perm = (mode as u32) & 0o7777 & !self.umask;
        match kind {
            S_IFIFO => self.change(p, |l| l.make_fifo(p, perm, now))?,
            S_IFSOCK => self.change(p, |l| l.make_socket(p, perm, now))?,
            _ => self.change(p, |l| l.create_file(p, perm, now))?,
        }
        let st = self.view()?.stat(p).map_err(layer_errno)?;
        self.notify(p, st.number, false, IN_CREATE, 0, 0);
        Ok(0)
    }

    /// Bind creates a socket node. Its number follows renames and differs on rebind.
    pub(crate) fn bind_node(&mut self, raw: &[u8]) -> Result<belljar_image::Number, Flow> {
        let mut path = PathBuf::root();
        let found = self.lookup_raw_in_layer(flags::AT_FDCWD, raw, false, &mut path)?;
        if found.stat.is_some() {
            return Err(Flow::Err(98)); // EADDRINUSE
        }
        let p = path.as_bytes();
        let now = self.clock_ns();
        let perm = 0o777 & !self.umask;
        self.change(p, |l| l.make_socket(p, perm, now))?;
        let st = self.view()?.stat(p).map_err(layer_errno)?;
        self.notify(p, st.number, false, IN_CREATE, 0, 0);
        Ok(st.number)
    }

    pub(crate) fn l_unlinkat(&mut self, dirfd: u64, addr: u64, at_flags: u64) -> Result<i64, Flow> {
        if at_flags & !AT_REMOVEDIR != 0 {
            return Err(Flow::Err(errno::EINVAL));
        }
        if at_flags & AT_REMOVEDIR != 0 {
            let raw = self.path(addr)?;
            let trimmed = match raw.iter().rposition(|&b| b != b'/') {
                Some(end) => &raw[..=end],
                None => raw,
            };
            let base = match trimmed.iter().rposition(|&b| b == b'/') {
                Some(slash) => &trimmed[slash + 1..],
                None => trimmed,
            };
            if base == b"." {
                return Err(Flow::Err(errno::EINVAL));
            }
            if base == b".." {
                return Err(Flow::Err(errno::ENOTEMPTY));
            }
        }
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(dirfd, addr, false, &mut path)?;
        let st = found.stat.ok_or(Flow::Err(errno::ENOENT))?;
        let folder = st.kind == Kind::Folder;
        if at_flags & AT_REMOVEDIR != 0 {
            if !folder {
                return Err(Flow::Err(errno::ENOTDIR));
            }
            if path.as_bytes().is_empty() {
                return Err(Flow::Err(errno::EBUSY));
            }
        } else if folder {
            return Err(Flow::Err(errno::EISDIR));
        }
        let p = path.as_bytes();
        if !folder && self.has_open_node(st.number) {
            let mut orphan = PathBuf::root();
            self.orphan_path(st.number, &mut orphan);
            let dst = orphan.as_bytes();
            self.change(p, |l| l.rename(p, dst))?;
            self.move_open_paths(p, dst, &st);
        } else {
            self.change(p, |l| l.remove(p))?;
        }
        self.notify(p, st.number, folder, IN_DELETE, IN_DELETE_SELF, 0);
        Ok(0)
    }

    fn has_open_node(&self, target: u32) -> bool {
        self.descs.iter().any(|desc| {
            desc.refs > 0
                && matches!(
                    desc.slot,
                    Slot::Node {
                        number,
                        folder: false,
                        ..
                    } if number == target
                )
        })
    }

    fn orphan_path(&self, number: u32, out: &mut PathBuf) {
        let use_tmp = self
            .view()
            .ok()
            .and_then(|v| v.stat(b"tmp").ok())
            .is_some_and(|st| st.kind == Kind::Folder)
            && !crate::read_only::covers(self.read_only, b"tmp");
        if use_tmp {
            let _ = out.push(b"tmp");
        }
        let mut name = [0u8; 64];
        let mut n = UNLINKED_PREFIX.len();
        name[..n].copy_from_slice(UNLINKED_PREFIX);
        n += write_hex_u64(&mut name[n..], u64::from(number));
        name[n] = b'-';
        n += 1;
        n += write_hex_u64(&mut name[n..], self.changes);
        let _ = out.push(&name[..n]);
    }

    /// Removes the hidden backing file of an unlinked open node once its last description closes.
    pub(crate) fn release_unlinked_node(&mut self, d: usize, path_len: u16, number: u32) {
        if self.has_open_node(number) {
            return;
        }
        let mut copy = [0u8; PATH_MAX];
        let len = usize::from(path_len).min(PATH_MAX);
        {
            let Some(zone) = self.layer.as_ref() else {
                return;
            };
            let (paths, _) = zone.paths.as_chunks::<PATH_MAX>();
            let Some(buf) = paths.get(d) else {
                return;
            };
            if !is_unlinked_path(&buf[..len]) {
                return;
            }
            copy[..len].copy_from_slice(&buf[..len]);
        }
        let _ = self.change(&copy[..len], |l| l.remove(&copy[..len]));
    }

    /// Removes any hidden unlinked-file entries still held by open descriptors before world exit.
    pub(crate) fn cleanup_unlinked(&mut self) {
        if self.layer.is_none() {
            return;
        }
        let mut copy = [0u8; PATH_MAX];
        for d in 0..self.descs.len() {
            let Slot::Node {
                path,
                folder: false,
                ..
            } = self.descs[d].slot
            else {
                continue;
            };
            if self.descs[d].refs == 0 {
                continue;
            }
            let len = usize::from(path).min(PATH_MAX);
            let is_orphan = {
                let Some(zone) = self.layer.as_ref() else {
                    break;
                };
                let (paths, _) = zone.paths.as_chunks::<PATH_MAX>();
                match paths.get(d) {
                    Some(buf) if is_unlinked_path(&buf[..len]) => {
                        copy[..len].copy_from_slice(&buf[..len]);
                        true
                    }
                    _ => false,
                }
            };
            if is_orphan {
                let _ = self.change(&copy[..len], |l| l.remove(&copy[..len]));
            }
        }
    }

    pub(crate) fn l_renameat2(
        &mut self,
        olddir: u64,
        old: u64,
        newdir: u64,
        new: u64,
        rflags: u64,
    ) -> Result<i64, Flow> {
        if rflags & !RENAME_NOREPLACE != 0 {
            return Err(Flow::Err(errno::EINVAL));
        }
        let (mut from_path, mut to_path) = (PathBuf::root(), PathBuf::root());
        let from = self.lookup_in_layer(olddir, old, false, &mut from_path)?;
        let to = self.lookup_in_layer(newdir, new, false, &mut to_path)?;
        let src = from.stat.ok_or(Flow::Err(errno::ENOENT))?;
        if let Some(dst) = to.stat {
            if rflags & RENAME_NOREPLACE != 0 {
                return Err(Flow::Err(errno::EEXIST));
            }
            match (src.kind == Kind::Folder, dst.kind == Kind::Folder) {
                (false, true) => return Err(Flow::Err(errno::EISDIR)),
                (true, false) => return Err(Flow::Err(errno::ENOTDIR)),
                _ => {}
            }
        }
        let (f, t) = (from_path.as_bytes(), to_path.as_bytes());
        self.writable(t)?;
        self.change(f, |l| l.rename(f, t))?;
        if f != t {
            self.move_open_paths(f, t, &src);
        }
        if self.watching() && f != t {
            let folder = src.kind == Kind::Folder;
            if let Some(dst) = to.stat {
                self.notify(t, dst.number, folder, 0, IN_DELETE_SELF, 0);
            }
            let cookie = self.next_cookie();
            self.notify(f, src.number, folder, IN_MOVED_FROM, 0, cookie);
            self.notify(t, src.number, folder, IN_MOVED_TO, IN_MOVE_SELF, cookie);
        }
        Ok(0)
    }

    // The layer commits first. All duplicates and inherited descriptors share
    // these descriptions, including a writer flushing after a successful rename.
    fn move_open_paths(&mut self, from: &[u8], to: &[u8], src: &Stat) {
        let Some(zone) = self.layer.as_mut() else {
            return;
        };
        let (paths, _) = zone.paths.as_chunks_mut::<PATH_MAX>();
        for (desc, buf) in self.descs.iter_mut().zip(paths) {
            let Slot::Node { path, number, .. } = &mut desc.slot else {
                continue;
            };
            if *number == src.number {
                buf[..to.len()].copy_from_slice(to);
                *path = to.len() as u16;
                continue;
            }
            if src.kind != Kind::Folder || *path == PATH_UNKNOWN {
                continue;
            }
            let len = usize::from(*path);
            let old = &buf[..len];
            if old.starts_with(from) && old.get(from.len()) == Some(&b'/') {
                let new_len = to.len() + len - from.len();
                if new_len <= PATH_MAX {
                    buf.copy_within(from.len()..len, to.len());
                    buf[..to.len()].copy_from_slice(to);
                    *path = new_len as u16;
                }
            }
        }
    }

    pub(crate) fn l_symlinkat(&mut self, target: u64, newdir: u64, link: u64) -> Result<i64, Flow> {
        let mut t = PathBuf::root();
        t.set(self.path(target)?)?;
        if t.as_bytes().is_empty() {
            return Err(Flow::Err(errno::ENOENT));
        }
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(newdir, link, false, &mut path)?;
        if found.stat.is_some() {
            return Err(Flow::Err(errno::EEXIST));
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        self.change(p, |l| l.symlink(p, t.as_bytes(), now))?;
        self.notify_path(p, IN_CREATE, 0);
        Ok(0)
    }

    pub(crate) fn l_readlinkat(&mut self, dirfd: u64, addr: u64, buf: u64, size: u64) -> i64 {
        if (size as i64) <= 0 {
            return -errno::EINVAL;
        }
        let mut path = PathBuf::root();
        let found = match self.lookup_in_layer(dirfd, addr, false, &mut path) {
            Ok(f) => f,
            Err(e) => return -e,
        };
        match found.stat {
            Some(st) if st.kind == Kind::Symlink => {}
            Some(_) => return -errno::EINVAL,
            None => return -errno::ENOENT,
        }
        let Some(zone) = self.layer.as_ref() else {
            return -errno::EIO;
        };
        let Ok(view) = LayerView::open(zone.mem, &self.image) else {
            return -errno::EIO;
        };
        let target = match view.read_link(path.as_bytes()) {
            Ok(t) => t,
            Err(e) => return -layer_errno(e),
        };
        let n = target.len().min(size as usize);
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&target[..n]);
        n as i64
    }

    pub(crate) fn l_truncate(&mut self, addr: u64, len: u64) -> Result<i64, Flow> {
        if (len as i64) < 0 {
            return Err(Flow::Err(errno::EINVAL));
        }
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(flags::AT_FDCWD, addr, true, &mut path)?;
        let st = found.stat.ok_or(Flow::Err(errno::ENOENT))?;
        match st.kind {
            Kind::Folder => return Err(Flow::Err(errno::EISDIR)),
            Kind::File => {}
            _ => return Err(Flow::Err(errno::EINVAL)),
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        self.change(p, |l| l.truncate(p, len, now))?;
        self.notify_path(p, IN_MODIFY, IN_MODIFY);
        Ok(0)
    }

    pub(crate) fn l_ftruncate(&mut self, fd: u64, len: u64) -> Result<i64, Flow> {
        if (len as i64) < 0 {
            return Err(Flow::Err(errno::EINVAL));
        }
        let mut path = PathBuf::root();
        let slot = self.node(fd, &mut path)?;
        match slot {
            Slot::Node { folder: true, .. } => return Err(Flow::Err(errno::EISDIR)),
            Slot::Node { write: false, .. } => return Err(Flow::Err(errno::EINVAL)),
            _ => {}
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        self.change(p, |l| l.truncate(p, len, now))?;
        self.notify_path(p, IN_MODIFY, IN_MODIFY);
        Ok(0)
    }

    pub(crate) fn l_fchmod(&mut self, fd: u64, mode: u64) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        self.node(fd, &mut path)?;
        let now = self.clock_ns();
        let p = path.as_bytes();
        self.change(p, |l| l.chmod(p, (mode as u32) & 0o7777, now))?;
        self.notify_path(p, IN_ATTRIB, IN_ATTRIB);
        Ok(0)
    }

    pub(crate) fn l_fchmodat(&mut self, dirfd: u64, addr: u64, mode: u64) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        let found = self.lookup_in_layer(dirfd, addr, true, &mut path)?;
        if found.stat.is_none() {
            return Err(Flow::Err(errno::ENOENT));
        }
        let now = self.clock_ns();
        let p = path.as_bytes();
        self.change(p, |l| l.chmod(p, (mode as u32) & 0o7777, now))?;
        self.notify_path(p, IN_ATTRIB, IN_ATTRIB);
        Ok(0)
    }

    /// `linkat`: a layer keeps no hard links, so a link is `EPERM` for a file that exists, which is
    /// what Linux answers for a filesystem that has none, and a program copies.
    /// `linkat`: a layer holds no hard link, and nor does an image, so the new name is a copy of
    /// what the old one names, with its mode and time (ADR rncn): a file's bytes, a symlink's
    /// target, a FIFO or a socket node. A later change through one name is not seen through the
    /// other. A folder is `EPERM`, as Linux gives. A spill that cuts a file's copy short is kept in
    /// `link_copy`, and the call asked again goes on from it.
    pub(crate) fn l_linkat(
        &mut self,
        olddir: u64,
        old: u64,
        newdir: u64,
        new: u64,
        at_flags: u64,
    ) -> Result<i64, Flow> {
        if at_flags & !(flags::AT_SYMLINK_FOLLOW | flags::AT_EMPTY_PATH) != 0 {
            return Err(Flow::Err(errno::EINVAL));
        }
        let follow = at_flags & flags::AT_SYMLINK_FOLLOW != 0;
        let (mut from_path, mut to_path) = (PathBuf::root(), PathBuf::root());
        let from = self.lookup_in_layer(olddir, old, follow, &mut from_path)?;
        let src = from.stat.ok_or(Flow::Err(errno::ENOENT))?;
        let to = self.lookup_in_layer(newdir, new, false, &mut to_path)?;
        let resume = match (to.stat, self.link_copy.take()) {
            (None, _) => None,
            (Some(_), Some((number, done))) if number == src.number && src.kind == Kind::File => {
                Some(done)
            }
            (Some(_), _) => return Err(Flow::Err(errno::EEXIST)),
        };
        let (f, t) = (from_path.as_bytes(), to_path.as_bytes());
        let (mode, time) = (src.mode, src.modified);
        match src.kind {
            Kind::Folder => return Err(Flow::Err(errno::EPERM)),
            Kind::Symlink => {
                let mut target = PathBuf::root();
                target.set(self.view()?.read_link(f).map_err(layer_errno)?)?;
                self.change(t, |l| l.symlink(t, target.as_bytes(), time))?;
            }
            Kind::Fifo => self.change(t, |l| l.make_fifo(t, mode, time))?,
            Kind::Socket => self.change(t, |l| l.make_socket(t, mode, time))?,
            Kind::File => {
                let mut done = resume.unwrap_or(0);
                let copied = self.change(t, |l| {
                    if resume.is_none() {
                        l.create_file(t, mode, time)?;
                    }
                    let mut buf = [0u8; 4096];
                    while done < src.size {
                        let n = l.read_at(f, done, &mut buf)?;
                        if n == 0 {
                            break;
                        }
                        l.write(t, done, &buf[..n], time)?;
                        done += n as u64;
                    }
                    l.set_time(t, time)
                });
                if let Err(Flow::Spill { .. }) = copied
                    && self.layer_stat(t).is_some()
                {
                    self.link_copy = Some((src.number, done));
                }
                copied?;
            }
        }
        self.notify_path(t, IN_CREATE, 0);
        Ok(0)
    }

    /// `fchown`: every file of a world belongs to user 0 and group 0, so those, and `-1` for
    /// "leave it", are accepted and change nothing; any other owner is `EPERM`.
    pub(crate) fn l_fchown(&mut self, fd: u64, uid: u64, gid: u64) -> Result<i64, Flow> {
        self.slot(fd).map_err(Flow::Err)?;
        owner_kept(uid, gid)
    }

    /// `fchownat`, as `fchown` is, of the file the path names.
    pub(crate) fn l_fchownat(
        &mut self,
        dirfd: u64,
        addr: u64,
        uid: u64,
        gid: u64,
        at_flags: u64,
    ) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        let follow = at_flags & flags::AT_SYMLINK_NOFOLLOW == 0;
        let found = self.lookup_in_layer(dirfd, addr, follow, &mut path)?;
        if found.stat.is_none() {
            return Err(Flow::Err(errno::ENOENT));
        }
        owner_kept(uid, gid)
    }

    /// `utimensat`: sets the modification time, the one time the layer keeps. A null path sets it
    /// on the descriptor itself, as `futimens` does.
    pub(crate) fn l_utimensat(
        &mut self,
        dirfd: u64,
        addr: u64,
        times: u64,
        at_flags: u64,
    ) -> Result<i64, Flow> {
        let mut path = PathBuf::root();
        if addr == 0 {
            self.node(dirfd, &mut path)?;
        } else {
            let follow = at_flags & flags::AT_SYMLINK_NOFOLLOW == 0;
            let found = self.lookup_in_layer(dirfd, addr, follow, &mut path)?;
            if found.stat.is_none() {
                return Err(Flow::Err(errno::ENOENT));
            }
        }
        let now = self.clock_ns();
        let time = if times == 0 {
            now
        } else {
            // times[1], the modification time: tv_sec at 16, tv_nsec at 24.
            let t = self.mem.bytes(times, 32).ok_or(Flow::Err(errno::EFAULT))?;
            let secs = i64::from_le_bytes(t[16..24].try_into().unwrap_or([0; 8]));
            let nanos = i64::from_le_bytes(t[24..32].try_into().unwrap_or([0; 8]));
            match nanos {
                UTIME_OMIT => return Ok(0),
                UTIME_NOW => now,
                0..=999_999_999 => secs.saturating_mul(1_000_000_000).saturating_add(nanos),
                _ => return Err(Flow::Err(errno::EINVAL)),
            }
        };
        let p = path.as_bytes();
        self.change(p, |l| l.set_time(p, time))?;
        self.notify_path(p, IN_ATTRIB, IN_ATTRIB);
        Ok(0)
    }
}

/// A tree a path is resolved in: a layer over its image, or the image alone.
pub(crate) trait Tree {
    /// What `path` is.
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError>;
    /// The target of the symlink at `path`.
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError>;
}

impl Tree for LayerView<'_, '_, '_> {
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        LayerView::stat(self, path)
    }
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError> {
        LayerView::read_link(self, path)
    }
}

/// The image alone, as a tree: a sealed world's paths.
pub(crate) struct ImageTree<'i, 'a>(pub(crate) &'i belljar_image::Image<'a>);

impl ImageTree<'_, '_> {
    fn entry(&self, path: &[u8]) -> Result<belljar_image::Entry<'_>, LayerError> {
        let found = if path.is_empty() {
            self.0.root().map(Some)
        } else {
            self.0.find(path)
        };
        found
            .map_err(|_| LayerError::Damaged)?
            .ok_or(LayerError::NotFound)
    }
}

impl Tree for ImageTree<'_, '_> {
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        let e = self.entry(path)?;
        Ok(Stat {
            kind: e.kind(),
            mode: e.mode(),
            size: if e.kind() == Kind::Folder {
                0
            } else {
                e.size()
            },
            number: e.number(),
            modified: belljar_image::layer::time_of(&e),
        })
    }
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError> {
        let e = self.entry(path)?;
        if e.kind() != Kind::Symlink {
            return Err(LayerError::NotASymlink);
        }
        self.0.link_target(&e).map_err(|_| LayerError::Damaged)
    }
}

/// Resolves `raw` in `tree` from the folder `out` holds, and leaves the path found in `out`: `.` and `..` are taken by name, `..` at the
/// root stays at the root, and a symlink is followed, its absolute target from the world's root,
/// at most `MAX_LINKS` times. A symlink in the last name is followed only when `follow` says so,
/// or when the path ends with `/`. Each entry found is passed to `stat`, each path not found to
/// `miss`.
pub(crate) fn resolve_path(
    tree: &dyn Tree,
    raw: &[u8],
    follow: bool,
    out: &mut PathBuf,
    stat: &dyn Fn(&Stat),
    miss: &dyn Fn(&[u8]),
) -> Result<Found, i64> {
    if raw.first() == Some(&b'/') {
        out.clear();
    }
    let mut rest = PathBuf::root();
    rest.set(raw)?;
    let mut pos = 0usize;
    let mut links = 0u32;
    loop {
        let r = rest.as_bytes();
        while pos < r.len() && r[pos] == b'/' {
            pos += 1;
        }
        if pos == r.len() {
            // Nothing more: the path named a folder, with `/` at its end, or was `/` itself.
            let st = tree.stat(out.as_bytes()).map_err(layer_errno)?;
            if st.kind != Kind::Folder {
                return Err(errno::ENOTDIR);
            }
            stat(&st);
            return Ok(Found {
                stat: Some(st),
                trailing: true,
            });
        }
        let end = r[pos..]
            .iter()
            .position(|&c| c == b'/')
            .map_or(r.len(), |i| pos + i);
        let last = r[end..].iter().all(|&c| c == b'/');
        let trailing = last && end < r.len();
        let start = pos;
        pos = end;
        let comp = &r[start..end];
        if comp == b"." || comp == b".." {
            if comp == b".." {
                out.pop();
            }
            if last {
                let st = tree.stat(out.as_bytes()).map_err(layer_errno)?;
                stat(&st);
                return Ok(Found {
                    stat: Some(st),
                    trailing,
                });
            }
            continue;
        }
        if comp.len() > NAME_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        out.push(comp)?;
        let st = match tree.stat(out.as_bytes()) {
            Ok(st) => st,
            Err(LayerError::NotFound) => {
                miss(out.as_bytes());
                if last {
                    return Ok(Found {
                        stat: None,
                        trailing,
                    });
                }
                return Err(errno::ENOENT);
            }
            Err(LayerError::BadName) => return Err(errno::EINVAL),
            Err(e) => return Err(layer_errno(e)),
        };
        if st.kind == Kind::Symlink && (!last || follow || trailing) {
            links += 1;
            if links > MAX_LINKS {
                return Err(errno::ELOOP);
            }
            let target = tree.read_link(out.as_bytes()).map_err(layer_errno)?;
            if target.is_empty() {
                return Err(errno::ENOENT);
            }
            out.pop();
            if target[0] == b'/' {
                // The world's root is the image's: an absolute target starts there.
                out.clear();
            }
            // What follows the link, from its `/`: nothing when the link was the last name, so a
            // file target stays a file.
            rest.splice(pos, target)?;
            pos = 0;
            continue;
        }
        if !last && st.kind != Kind::Folder {
            return Err(errno::ENOTDIR);
        }
        if last {
            if trailing && st.kind != Kind::Folder {
                return Err(errno::ENOTDIR);
            }
            stat(&st);
            return Ok(Found {
                stat: Some(st),
                trailing,
            });
        }
    }
}

/// The path of the image's entry `number`, from the root, into `out`.
pub(crate) fn image_path(
    image: &belljar_image::Image<'_>,
    number: belljar_image::Number,
    out: &mut PathBuf,
) -> Result<(), i64> {
    let e = image.entry(number).map_err(|_| errno::EIO)?;
    out.set(e.path())
}

/// Whether a change of owner leaves the owner as it is: user 0 and group 0, or `-1` (as a
/// 32-bit value, which is how `chown` gives "no change").
fn owner_kept(uid: u64, gid: u64) -> Result<i64, Flow> {
    let kept = |id: u64| id == 0 || id as u32 == u32::MAX;
    if kept(uid) && kept(gid) {
        Ok(0)
    } else {
        Err(Flow::Err(errno::EPERM))
    }
}

/// Hidden prefix used to keep an unlinked regular file alive while open descriptors reference it.
const UNLINKED_PREFIX: &[u8] = b".belljar-unlinked-";

fn is_unlinked_path(path: &[u8]) -> bool {
    let base = match path.iter().rposition(|&b| b == b'/') {
        Some(slash) => &path[slash + 1..],
        None => path,
    };
    base.starts_with(UNLINKED_PREFIX)
}

fn write_hex_u64(dst: &mut [u8], mut val: u64) -> usize {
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
