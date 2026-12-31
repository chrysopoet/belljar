//! Descriptors and the open-file descriptions they name. A descriptor is a number that
//! names a description; the description holds the open file, its offset and its status flags, and
//! counts the descriptors that name it. Duplicates name one description, so they share its offset,
//! as on Linux. Close-on-exec is the descriptor's.
//!
//! The standard streams are descriptions too, `Slot::Stream`, named by 0 to 2 at the start: a
//! write to one goes to the host with the stream's number, wherever the descriptor that names it.

use crate::{
    FDS, INPUT_READ, Memory, STAT_SIZE, Sentry, Slot, Step, errno, flags, nr, put_u32, put_u64,
};

/// An open-file description. One whose `refs` is 0 is free, and a description of zeroes is free.
#[derive(Clone, Copy)]
pub(crate) struct Desc {
    /// The open file.
    pub(crate) slot: Slot,
    /// The descriptors and working folders that name it: 64 processes may each name it 1,024
    /// times.
    pub(crate) refs: u32,
    /// `O_NONBLOCK`, a status flag of the description.
    pub(crate) nonblock: bool,
}

impl Desc {
    /// A free description, all zeroes.
    pub(crate) const FREE: Desc = Desc {
        slot: Slot::File {
            number: 0,
            offset: 0,
        },
        refs: 0,
        nonblock: false,
    };
}

/// A descriptor in a process's table: 0 when it is closed, and otherwise the index of the
/// description it names plus one, so a table of zeroes has none open.
pub(crate) type Named = u16;

/// The description a descriptor's entry names.
pub(crate) const fn named(entry: Named) -> Option<usize> {
    match entry {
        0 => None,
        n => Some(n as usize - 1),
    }
}

/// The entry of a descriptor that names description `d`.
pub(crate) const fn naming(d: usize) -> Named {
    (d + 1) as Named
}

/// `O_NONBLOCK`.
pub(crate) const O_NONBLOCK: u64 = 0o4000;
/// `O_CLOEXEC`.
pub(crate) const O_CLOEXEC: u64 = 0o2000000;
/// `ioctl` request for the bytes waiting in a pipe.
const FIONREAD: u64 = 0x541B;
/// `ioctl` requests that set non-blocking mode, and set and clear close-on-exec.
const FIONBIO: u64 = 0x5421;
const FIOCLEX: u64 = 0x5451;
const FIONCLEX: u64 = 0x5450;
/// A pipe's `st_mode`: a FIFO only its owner reads and writes.
pub(crate) const FIFO_MODE: u32 = 0o010000 | 0o600;
/// `ioctl` on a descriptor that is not a terminal.
const ENOTTY: i64 = 25;

/// Makes the tables of a world's start: every description free but the three standard streams,
/// which PID 1's descriptors 0 to 2 name.
pub(crate) fn start_tables(fds: &mut [Named; FDS], descs: &mut [Desc; FDS]) {
    descs.fill(Desc::FREE);
    fds.fill(0);
    for i in 0..3 {
        fds[i] = naming(i);
        descs[i] = Desc {
            slot: Slot::Stream(i as u8),
            refs: 1,
            nonblock: false,
        };
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// The running process's descriptors.
    pub(crate) fn fds(&self) -> &[Named; FDS] {
        &self.procs.procs[self.procs.cur].fds
    }

    /// The running process's descriptors, to change.
    pub(crate) fn fds_mut(&mut self) -> &mut [Named; FDS] {
        &mut self.procs.procs[self.procs.cur].fds
    }

    /// Description `d`, if it is open.
    pub(crate) fn desc_at(&self, d: usize) -> Option<Desc> {
        self.descs.get(d).copied().filter(|desc| desc.refs != 0)
    }

    /// Description `d`, if it is open, to change.
    pub(crate) fn desc_at_mut(&mut self, d: usize) -> Option<&mut Desc> {
        self.descs.get_mut(d).filter(|desc| desc.refs != 0)
    }

    /// The descriptions that are free.
    pub(crate) fn free_descs(&self) -> usize {
        self.descs.iter().filter(|d| d.refs == 0).count()
    }

    /// The running process's descriptors that are closed.
    pub(crate) fn free_fds(&self) -> usize {
        self.fds().iter().filter(|&&f| f == 0).count()
    }

    /// The description `fd` names.
    pub(crate) fn desc_index(&self, fd: u64) -> Option<usize> {
        let fd = usize::try_from(fd).ok()?;
        named(*self.fds().get(fd)?)
    }

    /// The description process `p`'s `fd` names.
    pub(crate) fn desc_index_of(&self, p: usize, fd: u64) -> Option<usize> {
        let fd = usize::try_from(fd).ok()?;
        named(*self.procs.procs[p].fds.get(fd)?)
    }

    /// The open file `fd` names, or `EBADF`.
    pub(crate) fn slot(&self, fd: u64) -> Result<Slot, i64> {
        self.desc(fd).map(|d| d.slot).ok_or(errno::EBADF)
    }

    /// The open file `fd` names, to change: its offset is shared by every duplicate.
    pub(crate) fn slot_mut(&mut self, fd: u64) -> Option<&mut Slot> {
        let d = self.desc_index(fd)?;
        self.desc_at_mut(d).map(|d| &mut d.slot)
    }

    /// The description `fd` names.
    pub(crate) fn desc(&self, fd: u64) -> Option<Desc> {
        self.desc_index(fd).and_then(|d| self.desc_at(d))
    }

    /// Whether `fd` is an open descriptor.
    pub(crate) fn is_open(&self, fd: u64) -> bool {
        self.desc_index(fd).is_some()
    }

    /// The lowest free descriptor from `from` and a free description, or `EMFILE`. Nothing is
    /// taken until [`Sentry::place`].
    pub(crate) fn reserve(&self, from: usize) -> Result<(usize, usize), i64> {
        let fd = self
            .fds()
            .iter()
            .skip(from)
            .position(|&f| f == 0)
            .ok_or(errno::EMFILE)?
            + from;
        let desc = self
            .descs
            .iter()
            .position(|d| d.refs == 0)
            .ok_or(errno::EMFILE)?;
        Ok((fd, desc))
    }

    /// Opens `slot` as description `desc`, named by `fd`, both from [`Sentry::reserve`].
    pub(crate) fn place(&mut self, fd: usize, desc: usize, slot: Slot) {
        self.descs[desc] = Desc {
            slot,
            refs: 1,
            nonblock: false,
        };
        self.fds_mut()[fd] = naming(desc);
        self.mark_cloexec(fd as i64, false);
    }

    /// Opens `slot` under the lowest free descriptor, which it gives, or `EMFILE`.
    pub(crate) fn install(&mut self, slot: Slot) -> Result<usize, i64> {
        let (fd, desc) = self.reserve(0)?;
        self.place(fd, desc, slot);
        Ok(fd)
    }

    /// `close`: the descriptor goes, and the description with its last name.
    pub(crate) fn close(&mut self, fd: u64) -> i64 {
        self.close_as(fd, self.procs.cur)
    }

    /// `close_range(first, last, flags)`: every open descriptor from `first` to `last` is closed,
    /// or with `CLOSE_RANGE_CLOEXEC` marked close-on-exec. `first` after `last` or an unknown
    /// flag is `EINVAL`. `CLOSE_RANGE_UNSHARE` is accepted and changes nothing: each process
    /// here has a table of its own.
    pub(crate) fn close_range(&mut self, first: u64, last: u64, range_flags: u64) -> i64 {
        const UNSHARE: u64 = 1 << 1;
        const CLOEXEC: u64 = 1 << 2;
        // The two bounds are C `unsigned int`s, which the kernel truncates to 32 bits.
        let (first, last) = (first & 0xFFFF_FFFF, last & 0xFFFF_FFFF);
        if range_flags & !(UNSHARE | CLOEXEC) != 0 || first > last {
            return -errno::EINVAL;
        }
        if first >= FDS as u64 {
            return 0;
        }
        for fd in first..=last.min(FDS as u64 - 1) {
            if self.desc_index_of(self.procs.cur, fd).is_none() {
                continue;
            }
            if range_flags & CLOEXEC != 0 {
                self.mark_cloexec(fd as i64, true);
            } else {
                self.close(fd);
            }
        }
        0
    }

    /// `close` of a descriptor of process `p`: `p`'s record locks on the file go with it.
    pub(crate) fn close_as(&mut self, fd: u64, p: usize) -> i64 {
        let Some(d) = self.desc_index_of(p, fd) else {
            return -errno::EBADF;
        };
        if self.locks.used != 0 {
            self.record_locks_closed(d, p);
        }
        self.procs.procs[p].fds[fd as usize] = 0;
        self.mark_cloexec_of(p, fd as i64, false);
        self.release_desc(d);
        0
    }

    /// One name of description `d` is gone; the last closes it.
    pub(crate) fn release_desc(&mut self, d: usize) {
        let Some(desc) = self.desc_at_mut(d) else {
            return;
        };
        desc.refs -= 1;
        if desc.refs == 0 {
            let slot = desc.slot;
            if self.locks.used != 0 {
                self.desc_locks_closed(d);
            }
            // The last close of a file opened to write, while its path is still kept.
            if self.watching()
                && let Slot::Node {
                    write: true,
                    path,
                    number,
                    ..
                } = slot
            {
                self.notify_closed_write(d, path, number);
            }
            self.descs[d] = Desc::FREE;
            match slot {
                Slot::Pipe { pipe, read, write } => {
                    if read {
                        self.pipe_end_closed(usize::from(pipe), false);
                    }
                    if write {
                        self.pipe_end_closed(usize::from(pipe), true);
                    }
                }
                Slot::Socket {
                    rx,
                    tx,
                    shut,
                    local,
                } => {
                    self.socket_closed(rx, tx, shut);
                    if let Some(id) = local {
                        self.release_local_peer(id);
                    }
                }
                Slot::Inotify(i) => self.inotify_closed(i),
                Slot::Link { id, .. } => self.link_closed(id),
                Slot::Pty { pty, master } => self.pty_closed(pty, master),
                Slot::Node {
                    path,
                    number,
                    folder: false,
                    ..
                } => self.release_unlinked_node(d, path, number),
                _ => {}
            }
            // Its entries leave every epoll set; a counter or a set is free again. A
            // world with no entry and no counter or set pays this one test.
            if self.has_events() || matches!(slot, Slot::Event(_) | Slot::Epoll(_)) {
                self.event_desc_closed(d, slot);
            }
        }
    }

    /// Holds description `d` open for something other than a descriptor, such as a mapping;
    /// `release_desc` lets go of it.
    pub(crate) fn hold_desc(&mut self, d: usize) {
        if let Some(desc) = self.desc_at_mut(d) {
            desc.refs += 1;
        }
    }

    /// Makes `new` a name of description `d`, closing what `new` named before.
    fn name_again(&mut self, d: usize, new: usize, cloexec: bool) {
        if let Some(desc) = self.desc_at_mut(d) {
            desc.refs += 1;
        }
        if let Some(previous) = named(core::mem::take(&mut self.fds_mut()[new])) {
            if self.locks.used != 0 {
                self.record_locks_closed(previous, self.procs.cur);
            }
            self.release_desc(previous);
        }
        self.fds_mut()[new] = naming(d);
        self.mark_cloexec(new as i64, cloexec);
    }

    /// `dup`, and `fcntl`'s `F_DUPFD` and `F_DUPFD_CLOEXEC`: the lowest free descriptor from
    /// `from` names the description of `old`.
    pub(crate) fn dupfd(&mut self, old: u64, from: u64, cloexec: bool) -> i64 {
        let Some(d) = self.desc_index(old) else {
            return -errno::EBADF;
        };
        if from >= FDS as u64 {
            return -errno::EINVAL;
        }
        let from = from as usize;
        match self.fds().iter().skip(from).position(|&f| f == 0) {
            Some(i) => {
                self.name_again(d, from + i, cloexec);
                (from + i) as i64
            }
            None => -errno::EMFILE,
        }
    }

    /// `dup3`, which the C library's `dup2` calls: `new` names the description of `old`, closing
    /// what it named. Linux's checks, in its order.
    pub(crate) fn dup3(&mut self, old: u64, new: u64, dup_flags: u64) -> i64 {
        if dup_flags & !O_CLOEXEC != 0 || old == new {
            return -errno::EINVAL;
        }
        if new >= FDS as u64 {
            return -errno::EBADF;
        }
        let Some(d) = self.desc_index(old) else {
            return -errno::EBADF;
        };
        self.name_again(d, new as usize, dup_flags & O_CLOEXEC != 0);
        new as i64
    }

    /// Answers a call that makes descriptors, or a call on a standard stream or a pipe; `None`
    /// for any other, which the ordinary paths answer.
    pub(crate) fn descriptor_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        let value = match nr {
            nr::DUP => self.dupfd(a[0], 0, false),
            nr::DUP3 => self.dup3(a[0], a[1], a[2]),
            nr::PIPE2 => self.pipe2(a[0], a[1]),
            nr::SOCKETPAIR => self.socketpair(a[0], a[1], a[2], a[3]),
            nr::READ
            | nr::WRITE
            | nr::WRITEV
            | nr::RECVFROM
            | nr::SENDTO
            | nr::RECVMSG
            | nr::SENDMSG
            | nr::CONNECT
            | nr::BIND
            | nr::LISTEN
            | nr::ACCEPT
            | nr::ACCEPT4
            | nr::SETSOCKOPT
            | nr::GETSOCKNAME
            | nr::GETPEERNAME
            | nr::GETSOCKOPT
            | nr::SHUTDOWN
            | nr::PREAD64
            | nr::PWRITE64
            | nr::LSEEK
            | nr::FSTAT
            | nr::NEWFSTATAT
            | nr::GETDENTS64
            | nr::IOCTL
            | nr::FADVISE64
            | nr::FSYNC
            | nr::FDATASYNC
            | nr::FTRUNCATE
            | nr::FSTATFS
            | nr::FCHMOD
            | nr::FCHOWN => {
                // Only the slot's kind is looked at, in place: a file's call goes on to the
                // ordinary paths with nothing copied.
                let d = self.desc_index(a[0])?;
                let desc = self.desc_at(d)?;
                return match desc.slot {
                    Slot::Pty { pty, master } => {
                        let nonblock = desc.nonblock;
                        self.on_pty(pty, master, nonblock, nr, a)
                    }
                    _ if matches!(nr, nr::FSTATFS | nr::FCHMOD | nr::FCHOWN) => None,
                    Slot::Stream(n) => self.on_stream(n, nr, a),
                    Slot::Pipe { pipe, read, write } => {
                        let nonblock = desc.nonblock;
                        self.on_pipe(usize::from(pipe), (read, write), nonblock, nr, a)
                    }
                    Slot::Socket { rx, tx, shut, .. } => {
                        let nonblock = desc.nonblock;
                        self.on_socket(d, (usize::from(rx), usize::from(tx), shut), nonblock, nr, a)
                    }
                    Slot::Event(c) => {
                        let nonblock = desc.nonblock;
                        self.on_counter(usize::from(c), nonblock, nr, a)
                    }
                    Slot::Epoll(_) => self.on_epoll(nr, a),
                    Slot::Link {
                        id,
                        domain,
                        connected,
                        shut,
                    } => {
                        let nonblock = desc.nonblock;
                        self.on_link(d, (id, domain, connected, shut), nonblock, nr, a)
                    }
                    Slot::Inotify(i) => {
                        let nonblock = desc.nonblock;
                        self.on_inotify(usize::from(i), nonblock, nr, a)
                    }
                    _ => None,
                };
            }
            _ => return None,
        };
        Some(Step::Return(value))
    }

    /// A call on a standard stream: the input is an empty pipe whose writer has closed, and the
    /// output streams are pipes the host reads.
    fn on_stream(&mut self, n: u8, nr: u64, a: [u64; 6]) -> Option<Step> {
        Some(Step::Return(match nr {
            // The host gives the world's input, then its end: a read of at most `INPUT_READ`
            // bytes, the most one answer copies.
            nr::READ if n == 0 => {
                let mut args = a;
                args[0] = 0;
                args[2] = args[2].min(INPUT_READ);
                return Some(Step::Forward { nr, args });
            }
            nr::WRITE | nr::WRITEV if n != 0 => {
                let mut args = a;
                args[0] = u64::from(n);
                return Some(Step::Forward { nr, args });
            }
            nr::READ | nr::WRITE | nr::WRITEV => -errno::EBADF,
            _ => return self.on_fifo(nr, a, 0, FIFO_MODE),
        }))
    }

    /// The calls a pipe and a standard stream answer alike, as both are pipes; `waiting` is the
    /// bytes `FIONREAD` reports.
    pub(crate) fn on_fifo(
        &mut self,
        nr: u64,
        a: [u64; 6],
        waiting: u32,
        mode: u32,
    ) -> Option<Step> {
        Some(Step::Return(match nr {
            nr::PREAD64 | nr::PWRITE64 | nr::LSEEK | nr::FADVISE64 => -errno::ESPIPE,
            nr::FSTAT => self.write_fifo_stat(a[1], mode),
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(a[1]) => {
                self.write_fifo_stat(a[2], mode)
            }
            nr::NEWFSTATAT => return None,
            nr::GETDENTS64 => -errno::ENOTDIR,
            nr::FSYNC | nr::FDATASYNC | nr::FTRUNCATE => -errno::EINVAL,
            nr::IOCTL if a[1] == FIONREAD => match self.mem.bytes_mut(a[2], 4) {
                Some(out) => {
                    out.copy_from_slice(&waiting.to_le_bytes());
                    0
                }
                None => -errno::EFAULT,
            },
            nr::IOCTL if a[1] == FIONBIO => match self.mem.bytes(a[2], 4) {
                Some(b) => {
                    let on = b.iter().any(|&x| x != 0);
                    match self.desc_index(a[0]).and_then(|d| self.desc_at_mut(d)) {
                        Some(desc) => {
                            desc.nonblock = on;
                            0
                        }
                        None => -errno::EBADF,
                    }
                }
                None => -errno::EFAULT,
            },
            nr::IOCTL if a[1] == FIOCLEX || a[1] == FIONCLEX => {
                self.mark_cloexec(a[0] as i64, a[1] == FIOCLEX);
                0
            }
            nr::IOCTL => -ENOTTY,
            _ => return None,
        }))
    }

    /// Writes `struct stat` of a pipe or a socket at `buf`, with `mode`: a FIFO only its owner
    /// reads and writes, or a socket.
    pub(crate) fn write_fifo_stat(&mut self, buf: u64, mode: u32) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, 2); // st_dev: not the image's
        put_u32(out, 16, mode); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u32(out, 56, 4096); // st_blksize
        0
    }

    /// Closes every descriptor marked close-on-exec, each as `close` does.
    pub(crate) fn close_on_exec(&mut self) {
        let marks = self.procs.procs[self.procs.cur].cloexec;
        for (word, &bits) in marks.iter().enumerate() {
            let mut bits = bits;
            while bits != 0 {
                let fd = word * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                self.close(fd as u64);
            }
        }
        self.procs.procs[self.procs.cur].cloexec = [0; FDS / 64];
    }
}
