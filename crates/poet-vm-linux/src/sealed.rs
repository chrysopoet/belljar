//! Sealed-image filesystem syscalls, descriptor metadata (`fcntl`, `stat`, `statfs`, `getdents64`),
//! and path lookups on [`Sentry`].

use poet_vm_image::{Access, Entry, Kind, Last, Number, Stop};

use crate::layer::{self, Flow};
use crate::{
    Listing, Memory, PATH_MAX, PIPE_SIZE, STAT_SIZE, Sentry, Slot, errno, fd, flags, pipe,
};

const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_DUPFD_CLOEXEC: u64 = 1030;
/// The close-on-exec bit of `F_GETFD` and `F_SETFD`.
const FD_CLOEXEC: u64 = 1;

/// `struct statfs` on aarch64: eleven 8-byte fields, then four spare.
pub(crate) const STATFS_SIZE: usize = 120;
/// The file system type of a sealed world: Linux's EROFS, a read-only image.
const EROFS_MAGIC: u64 = 0xE0F5_E1E2;
/// The file system type of a world with a layer: Linux's overlay.
const OVERLAY_MAGIC: u64 = 0x794C_7630;
/// `ST_RDONLY`.
const ST_RDONLY: u64 = 1;

impl<'a, M: Memory> Sentry<'a, M> {
    /// The length of the NUL-terminated path at `addr`, which is at most `PATH_MAX` bytes without
    /// its NUL. The path itself is read in place from the program's memory: nothing is copied.
    pub(crate) fn path_len(&self, addr: u64) -> Result<usize, i64> {
        let mut len = 0usize;
        loop {
            if len >= PATH_MAX {
                return Err(errno::ENAMETOOLONG);
            }
            let at = addr.checked_add(len as u64).ok_or(errno::EFAULT)?;
            // A chunk where the memory allows it, else a byte: a path may end at a boundary.
            let chunk = if self.mem.bytes(at, 64).is_some() {
                64
            } else {
                1
            };
            let bytes = self.mem.bytes(at, chunk).ok_or(errno::EFAULT)?;
            if let Some(nul) = bytes.iter().position(|&b| b == 0) {
                return if len + nul > PATH_MAX {
                    Err(errno::ENAMETOOLONG)
                } else {
                    Ok(len + nul)
                };
            }
            len += bytes.len();
        }
    }

    /// The path of `len` bytes at `addr`, borrowed from the program's memory.
    pub(crate) fn path(&self, addr: u64) -> Result<&[u8], i64> {
        let len = self.path_len(addr)?;
        self.mem.bytes(addr, len).ok_or(errno::EFAULT)
    }

    /// Looks a path up from `from`, following links within the image, and records the lookup.
    /// Gives the number of the entry found.
    pub(crate) fn lookup(&self, from: Number, path: &[u8], last: Last) -> Result<Entry<'a>, i64> {
        if path.is_empty() {
            return Err(errno::ENOENT);
        }
        // The path is the program's, borrowed for this call; the entry found is the image's.
        match poet_vm_image::resolve(&self.image, from, path, last, Some(&self.reads)) {
            Ok(entry) => Ok(entry),
            Err(Stop::NotFound { .. }) => Err(errno::ENOENT),
            // `..` at the root stays at the root, as on Linux: resolved again by name.
            Err(Stop::AboveRoot) => self.lookup_by_name(from, path, last),
            Err(Stop::NotAFolder { .. }) => Err(errno::ENOTDIR),
            Err(Stop::Loop) => Err(errno::ELOOP),
            // An absolute target: the world's root is the image's, so the path is resolved
            // again from it, by name.
            Err(Stop::Leaves { .. }) => self.lookup_by_name(from, path, last),
            Err(Stop::Damaged(_)) => Err(errno::EIO),
        }
    }

    /// Resolves `path` from `from` by name, through every symlink, absolute targets from the
    /// world's root: the way a path is resolved when `poet-vm-image`'s own resolution stops at a
    /// symlink with an absolute target.
    fn lookup_by_name(&self, from: Number, path: &[u8], last: Last) -> Result<Entry<'a>, i64> {
        let mut out = layer::PathBuf::root();
        layer::image_path(&self.image, from, &mut out)?;
        let tree = layer::ImageTree(&self.image);
        layer::resolve_path(
            &tree,
            path,
            last == Last::Follow,
            &mut out,
            &|st| self.reads.record(Access::Stat, st.number),
            &|p| self.reads.record_miss(&[p]),
        )?;
        let path = out.as_bytes();
        let entry = if path.is_empty() {
            self.image.root().map(Some)
        } else {
            self.image.find(path)
        };
        entry.map_err(|_| errno::EIO)?.ok_or(errno::ENOENT)
    }

    /// The folder `dirfd` names, or the working folder for `AT_FDCWD`.
    pub(crate) fn base(&self, dirfd: u64) -> Result<Number, i64> {
        if dirfd == flags::AT_FDCWD {
            return self.cwd_number();
        }
        match self.slot(dirfd)? {
            Slot::Folder { number, .. } => Ok(number),
            // While the layer has no change, its folders are the image's.
            Slot::Node {
                folder: true,
                number,
                ..
            } if self.changes == 0 => Ok(number),
            Slot::File { .. }
            | Slot::Node { .. }
            | Slot::Device { .. }
            | Slot::Proc { .. }
            | Slot::Stream(_)
            | Slot::Pipe { .. }
            | Slot::Socket { .. }
            | Slot::Link { .. }
            | Slot::Event(_)
            | Slot::Epoll(_)
            | Slot::Inotify(_)
            | Slot::Pty { .. } => Err(errno::ENOTDIR),
        }
    }

    /// The folder `dirfd` names for `path`: Linux ignores `dirfd` when `path` is absolute.
    pub(crate) fn base_for(&self, dirfd: u64, path: &[u8]) -> Result<Number, i64> {
        if path.starts_with(b"/") {
            return Ok(self.root);
        }
        self.base(dirfd)
    }

    /// The entry a number names, borrowed from the image.
    pub(crate) fn entry(&self, number: Number) -> Result<Entry<'a>, i64> {
        self.image.entry(number).map_err(|_| errno::EIO)
    }

    /// The bytes of the image's file `number`, which a slot names by its number.
    pub(crate) fn image_bytes(&self, number: Number) -> Result<&'a [u8], i64> {
        let entry = self.entry(number)?;
        self.image.content(&entry).map_err(|_| errno::EIO)
    }

    /// The bytes of the image's file `number`, kept for the next read: the image does not change
    /// while a world runs.
    pub(crate) fn file_bytes(&mut self, number: Number) -> Result<&'a [u8], i64> {
        if self.file.0 != number {
            self.file = (number, self.image_bytes(number)?);
        }
        Ok(self.file.1)
    }

    /// `openat` in a sealed world. Nothing is written to, but a FIFO, which an open to write
    /// joins as one to read does ([`Self::open_fifo`]); `Err` is the FIFO's entry.
    pub(crate) fn openat(
        &mut self,
        dirfd: u64,
        path_addr: u64,
        open_flags: u64,
    ) -> Result<i64, poet_vm_image::Number> {
        if open_flags & (flags::CREAT | flags::TRUNC | flags::APPEND) != 0 {
            return Ok(-errno::EROFS);
        }
        let write = open_flags & flags::ACCMODE != 0;
        let result = (|| -> Result<usize, Flow> {
            let len = self.path_len(path_addr)?;
            let path = self.mem.bytes(path_addr, len).ok_or(errno::EFAULT)?;
            let from = self.base_for(dirfd, path)?;
            let listed = self.listing.as_mut().and_then(|l| l.candidate(from));
            let found = if let Some(entry) = listed.filter(|e| e.name() == path) {
                self.reads.record(Access::Lookup, entry.number());
                Ok(entry)
            } else {
                self.lookup(from, path, Last::Follow)
            };
            let entry = match found {
                Ok(entry) => entry,
                Err(_) if write => return Err(Flow::Err(errno::EROFS)),
                Err(e) => return Err(Flow::Err(e)),
            };
            let number = entry.number();
            if entry.kind() == Kind::Fifo && open_flags & flags::DIRECTORY != 0 {
                return Err(Flow::Err(errno::ENOTDIR));
            }
            if let Some(Err(fifo @ Flow::Fifo(_))) = layer::open_node(entry.kind(), number) {
                self.reads.record(Access::Open, number);
                return Err(fifo);
            }
            if write {
                return Err(Flow::Err(errno::EROFS));
            }
            self.reads.record(Access::Open, number);
            let slot = match entry.kind() {
                Kind::Folder => Slot::Folder {
                    number,
                    position: 0,
                },
                _ if open_flags & flags::DIRECTORY != 0 => return Err(Flow::Err(errno::ENOTDIR)),
                kind => {
                    if let Some(Err(flow)) = layer::open_node(kind, number) {
                        return Err(flow);
                    }
                    // The lookup has the entry: its bytes are kept for the reads that follow.
                    self.file = (number, self.image.content(&entry).map_err(|_| errno::EIO)?);
                    Slot::File { number, offset: 0 }
                }
            };
            Ok(self.install(slot)?)
        })();
        match result {
            Ok(fd) => Ok(fd as i64),
            Err(Flow::Fifo(number)) => Err(number),
            Err(Flow::Err(e)) => Ok(-e),
            Err(Flow::Spill { .. }) => Ok(-errno::EIO),
        }
    }

    /// `fcntl`, but its lock commands, which the `lock` module answers.
    /// A duplicate names the same description, so it shares the offset and the status flags; the
    /// close-on-exec mark is the descriptor's.
    pub(crate) fn fcntl(&mut self, fd: u64, cmd: u64, arg: u64) -> i64 {
        let Some(desc) = self.desc(fd) else {
            return -errno::EBADF;
        };
        let nonblock = if desc.nonblock { fd::O_NONBLOCK } else { 0 };
        match cmd {
            F_GETFD => i64::from(self.is_cloexec(fd)),
            F_SETFD => {
                self.mark_cloexec(fd as i64, arg & FD_CLOEXEC != 0);
                0
            }
            // `O_NONBLOCK`, and a layer file's `O_APPEND`, are the status flags a program may
            // change; the others are kept as they were opened.
            F_SETFL => {
                if let Some(d) = self.desc_index(fd).and_then(|d| self.desc_at_mut(d)) {
                    d.nonblock = arg & fd::O_NONBLOCK != 0;
                    if let Slot::Node { append, .. } = &mut d.slot {
                        *append = arg & flags::APPEND != 0;
                    }
                }
                0
            }
            F_GETFL => {
                let status = access_mode(&desc.slot);
                (status | nonblock) as i64
            }
            F_DUPFD | F_DUPFD_CLOEXEC => self.dupfd(fd, arg, cmd == F_DUPFD_CLOEXEC),
            // A pipe's size is fixed at Linux's default; a smaller one is answered with it.
            pipe::F_GETPIPE_SZ | pipe::F_SETPIPE_SZ => match desc.slot {
                Slot::Stream(_) | Slot::Pipe { .. }
                    if cmd == pipe::F_SETPIPE_SZ && arg > PIPE_SIZE as u64 =>
                {
                    -pipe::EPERM
                }
                Slot::Stream(_) | Slot::Pipe { .. } => PIPE_SIZE as i64,
                _ => -errno::EBADF,
            },
            _ => -errno::EINVAL,
        }
    }

    pub(crate) fn read(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        self.read_file(fd, buf, count, None)
    }

    pub(crate) fn pread(&mut self, fd: u64, buf: u64, count: u64, at: u64) -> i64 {
        if (at as i64) < 0 {
            return -errno::EINVAL;
        }
        self.read_file(fd, buf, count, Some(at))
    }

    /// A read of an image file, at `at` or, with `None`, at the descriptor's offset, which then
    /// moves past what was read.
    fn read_file(&mut self, fd: u64, buf: u64, count: u64, at: Option<u64>) -> i64 {
        let Some(d) = self.desc_index(fd) else {
            return -errno::EBADF;
        };
        let Slot::File { number, offset } = self.descs[d].slot else {
            return -errno::EISDIR;
        };
        // The bytes are the image's, borrowed apart from the memory, which the copy writes.
        let data = match self.file_bytes(number) {
            Ok(data) => data,
            Err(e) => return -e,
        };
        let from = at.unwrap_or(offset);
        let start = usize::try_from(from).unwrap_or(usize::MAX).min(data.len());
        let n = (data.len() - start).min(usize::try_from(count).unwrap_or(usize::MAX));
        // Only the bytes copied must be the program's: a read at the end of the file touches none.
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&data[start..start + n]);
        if at.is_none()
            && let Slot::File { offset, .. } = &mut self.descs[d].slot
        {
            *offset = from + n as u64;
        }
        self.reads.record(Access::Read, number);
        n as i64
    }

    /// `readlinkat` of a sealed world: the target of a symlink in the image.
    pub(crate) fn readlinkat(&mut self, dirfd: u64, path_addr: u64, buf: u64, size: u64) -> i64 {
        if (size as i64) <= 0 {
            return -errno::EINVAL;
        }
        let result = (|| -> Result<&'a [u8], i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, Last::NoFollow)?;
            if entry.kind() != Kind::Symlink {
                return Err(errno::EINVAL);
            }
            self.reads.record(Access::Stat, entry.number());
            self.image.link_target(&entry).map_err(|_| errno::EIO)
        })();
        let target = match result {
            Ok(t) => t,
            Err(e) => return -e,
        };
        let n = target.len().min(size as usize);
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&target[..n]);
        n as i64
    }

    pub(crate) fn lseek(&mut self, fd: u64, offset: i64, whence: u64) -> i64 {
        let Some(slot) = self.slot_mut(fd) else {
            return -errno::EBADF;
        };
        let Slot::File {
            number,
            offset: current,
        } = *slot
        else {
            return -errno::ESPIPE;
        };
        let base = match whence {
            flags::SEEK_SET => 0i64,
            flags::SEEK_CUR => current as i64,
            flags::SEEK_END => match self.file_bytes(number) {
                Ok(data) => data.len() as i64,
                Err(e) => return -e,
            },
            _ => return -errno::EINVAL,
        };
        let Some(Slot::File {
            offset: current, ..
        }) = self.slot_mut(fd)
        else {
            return -errno::ESPIPE;
        };
        match base.checked_add(offset) {
            Some(next) if next >= 0 => {
                *current = next as u64;
                next
            }
            _ => -errno::EINVAL,
        }
    }

    pub(crate) fn getdents(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        let (number, position) = match self.slot(fd) {
            Ok(Slot::Folder { number, position }) => (number, position),
            Ok(_) => return -errno::ENOTDIR,
            Err(e) => return -e,
        };
        let (answer, position) = self.list_image(number, position, buf, count);
        if let Some(Slot::Folder { position: p, .. }) = self.slot_mut(fd) {
            *p = position;
        }
        answer
    }

    /// Lists the image's folder `number` from `position` into `buf`: gives the answer and the
    /// position after it.
    pub(crate) fn list_image(
        &mut self,
        number: Number,
        mut position: u64,
        buf: u64,
        count: u64,
    ) -> (i64, u64) {
        let count = count as usize;
        let parent_of_root = self.root;
        let image = self.image;
        let folder = match image.entry(number) {
            Ok(e) => e,
            Err(_) => return (-errno::EIO, position),
        };
        let mut children = match image.list(&folder) {
            Ok(c) => c,
            Err(_) => return (-errno::EIO, position),
        };
        // The children before this position were given by earlier calls.
        let mut skip = position.saturating_sub(2) as usize;
        self.listing = image.list(&folder).ok().map(|children| Listing {
            folder: number,
            prefix: folder.path(),
            children,
            skip,
        });
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return (-errno::EFAULT, position);
        };
        let mut written = 0usize;
        let outcome = loop {
            // The record for `.` and `..` comes first, then the children in the image's order.
            let (ino, name, kind, child) = match position {
                0 => (folder.number() as u64, &b"."[..], Kind::Folder, false),
                1 => {
                    let parent = image
                        .parent(&folder)
                        .map(|p| p.number())
                        .unwrap_or(parent_of_root);
                    (parent as u64, &b".."[..], Kind::Folder, false)
                }
                _ => {
                    let next = if skip > 0 {
                        let n = skip;
                        skip = 0;
                        children.nth(n)
                    } else {
                        children.next()
                    };
                    match next {
                        Some(Ok(e)) => (e.number() as u64, e.name(), e.kind(), true),
                        Some(Err(_)) => break Err(errno::EIO),
                        None => break Ok(()),
                    }
                }
            };
            let len = dirent_len(name.len());
            if written + len > count {
                // The next record stays for the next call. A buffer too small for it, with
                // nothing written yet, is EINVAL, as on Linux: 0 means the end of the folder.
                break if written == 0 {
                    Err(errno::EINVAL)
                } else {
                    Ok(())
                };
            }
            write_dirent(
                &mut out[written..written + len],
                ino,
                position,
                name,
                kind,
                len,
            );
            if child {
                self.reads.record(Access::List, ino as Number);
            }
            written += len;
            position += 1;
        };
        let answer = match outcome {
            Ok(()) => written as i64,
            Err(e) => -e,
        };
        (answer, position)
    }

    pub(crate) fn fstat(&mut self, fd: u64, buf: u64) -> i64 {
        let number = match self.slot(fd) {
            Ok(Slot::File { number, .. }) | Ok(Slot::Folder { number, .. }) => number,
            Ok(Slot::Node { number, .. }) if self.changes == 0 => number,
            Ok(Slot::Node { .. }) => return -errno::EBADF,
            // A device's, a stream's and a pipe's stat are their own calls'; this is not reached.
            Ok(
                Slot::Device { .. }
                | Slot::Proc { .. }
                | Slot::Stream(_)
                | Slot::Pipe { .. }
                | Slot::Socket { .. }
                | Slot::Link { .. }
                | Slot::Event(_)
                | Slot::Epoll(_)
                | Slot::Inotify(_)
                | Slot::Pty { .. },
            ) => {
                return -errno::EBADF;
            }
            Err(e) => return -e,
        };
        match self.entry(number) {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    pub(crate) fn newfstatat(
        &mut self,
        dirfd: u64,
        path_addr: u64,
        buf: u64,
        at_flags: u64,
    ) -> i64 {
        if at_flags & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(path_addr) {
            return self.fstat(dirfd, buf);
        }
        let last = if at_flags & flags::AT_SYMLINK_NOFOLLOW != 0 {
            Last::NoFollow
        } else {
            Last::Follow
        };
        let result = (|| -> Result<Entry<'a>, i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Stat, entry.number());
            Ok(entry)
        })();
        match result {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    /// `faccessat`: whether the path exists and the world's user, uid 0, may use it as `mode`
    /// asks. A write is refused with `EROFS` in a sealed world; running needs an execute bit.
    pub(crate) fn faccessat(
        &mut self,
        dirfd: u64,
        path_addr: u64,
        mode: u64,
        at_flags: u64,
    ) -> i64 {
        if mode & !7 != 0 {
            return -errno::EINVAL;
        }
        let last = if at_flags & flags::AT_SYMLINK_NOFOLLOW != 0 {
            Last::NoFollow
        } else {
            Last::Follow
        };
        let result = (|| -> Result<(Kind, u32), i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Stat, entry.number());
            Ok((entry.kind(), entry.mode()))
        })();
        match result {
            Ok((kind, perm)) => access_answer(kind, perm, mode, self.layer.is_none()),
            Err(e) => -e,
        }
    }

    /// `statfs` of a path: the world's one file system, when the path exists.
    pub(crate) fn statfs(&mut self, path_addr: u64, buf: u64) -> i64 {
        let found = (|| -> Result<(), i64> {
            let path = self.path(path_addr)?;
            let from = self.base(flags::AT_FDCWD)?;
            let entry = self.lookup(from, path, Last::Follow)?;
            self.reads.record(Access::Stat, entry.number());
            Ok(())
        })();
        match found {
            Ok(()) => self.write_statfs(buf, false),
            Err(e) => -e,
        }
    }

    /// Writes `struct statfs` of the world's one file system at `buf`: the image, read
    /// only, when the world is sealed or the path takes no write (`read_only`); an overlay of it
    /// when the world has a layer.
    pub(crate) fn write_statfs(&mut self, buf: u64, read_only: bool) -> i64 {
        let sealed = self.layer.is_none() || read_only;
        let blocks = self.mem.image_span().map_or(0, |(lo, hi)| (hi - lo) / 4096);
        let Some(out) = self.mem.bytes_mut(buf, STATFS_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, if sealed { EROFS_MAGIC } else { OVERLAY_MAGIC }); // f_type
        put_u64(out, 8, 4096); // f_bsize
        put_u64(out, 16, blocks); // f_blocks
        put_u64(out, 64, 255); // f_namelen
        put_u64(out, 72, 4096); // f_frsize
        put_u64(out, 80, if sealed { ST_RDONLY } else { 0 }); // f_flags
        0
    }

    /// Writes `struct stat` for `entry` at `buf`.
    fn write_stat(&mut self, entry: &Entry<'a>, buf: u64) -> i64 {
        let out = match self.mem.bytes_mut(buf, STAT_SIZE) {
            Some(out) => out,
            None => return -errno::EFAULT,
        };
        let kind_bits = layer::kind_bits(entry.kind());
        let (secs, nanos) = entry.modified();
        out.fill(0);
        put_u64(out, 0, 1); // st_dev: one device, the image's
        put_u64(out, 8, entry.number() as u64); // st_ino: the entry number
        put_u32(out, 16, kind_bits | (entry.mode() & 0o7777)); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 48, entry.size()); // st_size
        put_u32(out, 56, 4096); // st_blksize
        put_u64(out, 64, entry.size().div_ceil(512)); // st_blocks
        // The image keeps one time, the modification time, and gives it for all three.
        for at in [72, 88, 104] {
            put_u64(out, at, secs as u64);
            put_u64(out, at + 8, nanos as u64);
        }
        0
    }
}

/// The access mode and status flags `F_GETFL` gives for an open `slot`, but `O_NONBLOCK`:
/// `O_RDONLY` (0), `O_WRONLY` (1) or `O_RDWR` (2) in the low bits.
pub(crate) fn access_mode(slot: &Slot) -> u64 {
    match *slot {
        Slot::File { .. } | Slot::Proc { .. } => 0,
        Slot::Device { .. } => 2,
        Slot::Folder { .. } => flags::DIRECTORY,
        Slot::Stream(n) => u64::from(n != 0),
        Slot::Pipe { read, write, .. } => match (read, write) {
            (true, true) => 2,
            (_, write) => u64::from(write),
        },
        Slot::Socket { .. }
        | Slot::Link { .. }
        | Slot::Event(_)
        | Slot::Epoll(_)
        | Slot::Pty { .. } => 2,
        Slot::Inotify(_) => 0,
        Slot::Node {
            read,
            write,
            append,
            folder,
            ..
        } => {
            let mode = match (read, write) {
                (_, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
            };
            let append = if append { flags::APPEND } else { 0 };
            let folder = if folder { flags::DIRECTORY } else { 0 };
            mode | append | folder
        }
    }
}

/// `faccessat`'s answer for a path of `kind` with permission bits `perm`, to `mode` (`R_OK` 4,
/// `W_OK` 2, `X_OK` 1), for uid 0. A write to a sealed world is `EROFS`.
pub(crate) fn access_answer(kind: Kind, perm: u32, mode: u64, sealed: bool) -> i64 {
    if mode & 2 != 0 && sealed {
        return -errno::EROFS;
    }
    if mode & 1 != 0 && kind != Kind::Folder && perm & 0o111 == 0 {
        return -errno::EACCES;
    }
    0
}

/// The length of a `linux_dirent64` record for a name of `name_len` bytes.
pub fn dirent_len(name_len: usize) -> usize {
    (19 + name_len + 1 + 7) & !7
}

fn write_dirent(out: &mut [u8], ino: u64, position: u64, name: &[u8], kind: Kind, len: usize) {
    write_dirent_kind(out, ino, position, name, layer::d_type(kind), len);
}

pub(crate) fn write_dirent_kind(
    out: &mut [u8],
    ino: u64,
    position: u64,
    name: &[u8],
    d_type: u8,
    len: usize,
) {
    put_u64(out, 0, ino);
    // d_off is the position of the record after this one.
    put_u64(out, 8, position + 1);
    out[16..18].copy_from_slice(&(len as u16).to_le_bytes());
    out[18] = d_type;
    out[19..19 + name.len()].copy_from_slice(name);
    out[19 + name.len()..len].fill(0);
}

pub(crate) fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

pub(crate) fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
