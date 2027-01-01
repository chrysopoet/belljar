//! Mutating filesystem syscalls and unlinked-file orphan cleanup over a layer.

use poet_vm_image::Kind;
use poet_vm_image::layer::Stat;

use crate::inotify::{
    IN_ATTRIB, IN_CREATE, IN_DELETE, IN_DELETE_SELF, IN_MODIFY, IN_MOVE_SELF, IN_MOVED_FROM,
    IN_MOVED_TO,
};
use crate::{Memory, PATH_MAX, Sentry, Slot, errno, flags};

use super::{
    AT_REMOVEDIR, Flow, PATH_UNKNOWN, PathBuf, RENAME_NOREPLACE, S_IFBLK, S_IFCHR, S_IFIFO, S_IFMT,
    S_IFREG, S_IFSOCK, UNLINKED_PREFIX, UTIME_NOW, UTIME_OMIT, is_unlinked_path, layer_errno,
    write_hex_u64,
};

impl<'a, M: Memory> Sentry<'a, M> {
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
    pub(crate) fn bind_node(&mut self, raw: &[u8]) -> Result<poet_vm_image::Number, Flow> {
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
