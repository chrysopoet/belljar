//! Descriptor open, read, write, seek, directory listing, and stat syscalls over a layer.

use poet_vm_image::layer::{Layer, LayerView, Stat};
use poet_vm_image::{Access, Kind};

use crate::inotify::{IN_CREATE, IN_MODIFY};
use crate::{Memory, PATH_MAX, STAT_SIZE, Sentry, Slot, errno, flags, put_u32, put_u64};

use super::{
    Flow, Found, MAX_WRITE, PATH_UNKNOWN, PathBuf, UNLINKED_PREFIX, d_type, is_unlinked_path,
    kind_bits, layer_errno, open, open_node,
};

impl<'a, M: Memory> Sentry<'a, M> {
    /// `openat` to read while the layer has no change: the sealed world's lookup, by number, so a
    /// read-only start costs what a sealed one does. The path is worked out only if a change
    /// comes later and the descriptor needs it.
    pub(crate) fn l_open_image(&mut self, dirfd: u64, addr: u64, oflags: u64) -> Result<i64, Flow> {
        let result = (|| -> Result<(usize, Slot), Flow> {
            let path = self.path(addr)?;
            let from = self.base_for(dirfd, path)?;
            let last = if oflags & open::NOFOLLOW != 0 {
                poet_vm_image::Last::NoFollow
            } else {
                poet_vm_image::Last::Follow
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
}
