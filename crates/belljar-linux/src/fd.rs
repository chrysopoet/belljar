//! Descriptors and the open-file descriptions they name (ADR 0033). A descriptor is a number that
//! names a description; the description holds the open file, its offset and its status flags, and
//! counts the descriptors that name it. Duplicates name one description, so they share its offset,
//! as on Linux. Close-on-exec is the descriptor's (ADR 0032).
//!
//! The standard streams are descriptions too, `Slot::Stream`, named by 0 to 2 at the start: a
//! write to one goes to the host with the stream's number, wherever the descriptor that names it.

use crate::{FDS, Memory, STAT_SIZE, Sentry, Slot, Step, errno, flags, nr, put_u32, put_u64};

/// An open-file description.
#[derive(Clone, Copy)]
pub(crate) struct Desc<'a> {
    /// The open file.
    pub(crate) slot: Slot<'a>,
    /// The descriptors that name it.
    pub(crate) refs: u8,
    /// `O_NONBLOCK`, a status flag of the description.
    pub(crate) nonblock: bool,
}

/// `O_NONBLOCK`.
pub(crate) const O_NONBLOCK: u64 = 0o4000;
/// `O_CLOEXEC`.
pub(crate) const O_CLOEXEC: u64 = 0o2000000;
/// `ioctl` request for the bytes waiting in a pipe.
const FIONREAD: u64 = 0x541B;
/// `ioctl` requests that set non-blocking mode, and set and clear close-on-exec (ADR 0044).
const FIONBIO: u64 = 0x5421;
const FIOCLEX: u64 = 0x5451;
const FIONCLEX: u64 = 0x5450;
/// A pipe's `st_mode`: a FIFO only its owner reads and writes.
pub(crate) const FIFO_MODE: u32 = 0o010000 | 0o600;
/// `ioctl` on a descriptor that is not a terminal.
const ENOTTY: i64 = 25;

/// The descriptor table at a world's start: 0 to 2 name the three standard streams.
pub(crate) const fn start_tables<'a>() -> ([Option<u8>; FDS], [Option<Desc<'a>>; FDS]) {
    let mut fds = [None; FDS];
    let mut descs = [None; FDS];
    let mut i = 0;
    while i < 3 {
        fds[i] = Some(i as u8);
        descs[i] = Some(Desc {
            slot: Slot::Stream(i as u8),
            refs: 1,
            nonblock: false,
        });
        i += 1;
    }
    (fds, descs)
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// The description `fd` names.
    pub(crate) fn desc_index(&self, fd: u64) -> Option<usize> {
        let fd = usize::try_from(fd).ok()?;
        self.fds.get(fd).copied().flatten().map(usize::from)
    }

    /// The open file `fd` names, or `EBADF`.
    pub(crate) fn slot(&self, fd: u64) -> Result<Slot<'a>, i64> {
        self.desc_index(fd)
            .and_then(|d| self.descs[d])
            .map(|d| d.slot)
            .ok_or(errno::EBADF)
    }

    /// The open file `fd` names, to change: its offset is shared by every duplicate.
    pub(crate) fn slot_mut(&mut self, fd: u64) -> Option<&mut Slot<'a>> {
        let d = self.desc_index(fd)?;
        self.descs[d].as_mut().map(|d| &mut d.slot)
    }

    /// The description `fd` names.
    pub(crate) fn desc(&self, fd: u64) -> Option<Desc<'a>> {
        self.desc_index(fd).and_then(|d| self.descs[d])
    }

    /// Whether `fd` is an open descriptor.
    pub(crate) fn is_open(&self, fd: u64) -> bool {
        self.desc_index(fd).is_some()
    }

    /// The lowest free descriptor from `from` and a free description, or `EMFILE`. Nothing is
    /// taken until [`Sentry::place`].
    pub(crate) fn reserve(&self, from: usize) -> Result<(usize, usize), i64> {
        let fd = self
            .fds
            .iter()
            .skip(from)
            .position(Option::is_none)
            .ok_or(errno::EMFILE)?
            + from;
        let desc = self
            .descs
            .iter()
            .position(Option::is_none)
            .ok_or(errno::EMFILE)?;
        Ok((fd, desc))
    }

    /// Opens `slot` as description `desc`, named by `fd`, both from [`Sentry::reserve`].
    pub(crate) fn place(&mut self, fd: usize, desc: usize, slot: Slot<'a>) {
        self.descs[desc] = Some(Desc {
            slot,
            refs: 1,
            nonblock: false,
        });
        self.fds[fd] = Some(desc as u8);
        self.mark_cloexec(fd as i64, false);
    }

    /// Opens `slot` under the lowest free descriptor, which it gives, or `EMFILE`.
    pub(crate) fn install(&mut self, slot: Slot<'a>) -> Result<usize, i64> {
        let (fd, desc) = self.reserve(0)?;
        self.place(fd, desc, slot);
        Ok(fd)
    }

    /// `close`: the descriptor goes, and the description with its last name.
    pub(crate) fn close(&mut self, fd: u64) -> i64 {
        self.close_as(fd, self.procs.cur)
    }

    /// `close` of a descriptor of process `p`, whose table is the sentry's now: `p`'s record
    /// locks on the file go with it (ADR 0066).
    pub(crate) fn close_as(&mut self, fd: u64, p: usize) -> i64 {
        let Some(d) = self.desc_index(fd) else {
            return -errno::EBADF;
        };
        if self.locks.used != 0 {
            self.record_locks_closed(d, p);
        }
        self.fds[fd as usize] = None;
        self.mark_cloexec(fd as i64, false);
        self.release_desc(d);
        0
    }

    /// One name of description `d` is gone; the last closes it.
    pub(crate) fn release_desc(&mut self, d: usize) {
        let Some(desc) = self.descs[d].as_mut() else {
            return;
        };
        desc.refs -= 1;
        if desc.refs == 0 {
            let slot = desc.slot;
            if self.locks.used != 0 {
                self.desc_locks_closed(d);
            }
            self.descs[d] = None;
            match slot {
                Slot::Pipe { pipe, write } => self.pipe_end_closed(usize::from(pipe), write),
                Slot::Socket { rx, tx, shut } => self.socket_closed(rx, tx, shut),
                _ => {}
            }
            // Its entries leave every epoll set; a counter or a set is free again (ADR 0061). A
            // world with no entry and no counter or set pays this one test.
            if self.has_events() || matches!(slot, Slot::Event(_) | Slot::Epoll(_)) {
                self.event_desc_closed(d, slot);
            }
        }
    }

    /// Makes `new` a name of description `d`, closing what `new` named before.
    fn name_again(&mut self, d: usize, new: usize, cloexec: bool) {
        if let Some(desc) = self.descs[d].as_mut() {
            desc.refs += 1;
        }
        if let Some(previous) = self.fds[new].take() {
            if self.locks.used != 0 {
                self.record_locks_closed(usize::from(previous), self.procs.cur);
            }
            self.release_desc(usize::from(previous));
        }
        self.fds[new] = Some(d as u8);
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
        match self.fds.iter().skip(from).position(Option::is_none) {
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
            | nr::FTRUNCATE => {
                // Only the slot's kind is looked at, in place: a file's call goes on to the
                // ordinary paths with nothing copied (ADR 0033).
                let d = self.desc_index(a[0])?;
                let desc = self.descs[d].as_ref()?;
                return match desc.slot {
                    Slot::Stream(n) => self.on_stream(n, nr, a),
                    Slot::Pipe { pipe, write } => {
                        let nonblock = desc.nonblock;
                        self.on_pipe(usize::from(pipe), write, nonblock, nr, a)
                    }
                    Slot::Socket { rx, tx, shut } => {
                        let nonblock = desc.nonblock;
                        self.on_socket(d, (usize::from(rx), usize::from(tx), shut), nonblock, nr, a)
                    }
                    Slot::Event(c) => {
                        let nonblock = desc.nonblock;
                        self.on_counter(usize::from(c), nonblock, nr, a)
                    }
                    Slot::Epoll(_) => self.on_epoll(nr, a),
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
            nr::READ if n == 0 => 0,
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
                    match self.desc_index(a[0]).and_then(|d| self.descs[d].as_mut()) {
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

    /// Closes every descriptor marked close-on-exec (ADR 0032), each as `close` does.
    pub(crate) fn close_on_exec(&mut self) {
        for fd in 0..FDS {
            if self.cloexec[fd / 64] & (1 << (fd % 64)) != 0 {
                self.close(fd as u64);
            }
        }
        self.cloexec = [0; FDS / 64];
    }
}
