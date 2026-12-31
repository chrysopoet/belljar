//! A pair of connected sockets: `socketpair` of `AF_UNIX`, `SOCK_STREAM` or
//! `SOCK_SEQPACKET`. Each direction is a pipe, so a socket reads, writes, waits, is
//! polled and ends as a pipe does: a read of a pair whose peer closed is 0, a write to it is
//! `EPIPE` after `SIGPIPE`. What is not a pipe's is here: the creation, `recvfrom` and `sendto`
//! of a connected socket, its stat and its name. Local streams share the data path.
//!
//! Message boundaries of `SOCK_SEQPACKET` are not kept: both types carry a stream of bytes.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::pipe::{Pieces, UIO_MAXIOV};
use crate::{Memory, Sentry, Slot, Step, errno, nr};

/// `AF_UNIX`, also `AF_LOCAL`.
pub(crate) const AF_UNIX: u64 = 1;
/// `SOCK_STREAM` and `SOCK_SEQPACKET`; the type's flags are above its low four bits.
const SOCK_STREAM: u64 = 1;
const SOCK_SEQPACKET: u64 = 5;
const SOCK_TYPE: u64 = 0xf;
/// `recvfrom`, `sendto`, `recvmsg`, and `sendmsg` flags this world carries.
const MSG_PEEK: u64 = 0x2;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;
/// Size of Linux aarch64 `struct msghdr`.
pub(crate) const MSGHDR_SIZE: usize = 56;

/// Parsed Linux aarch64 `struct msghdr`.
#[derive(Clone, Copy)]
pub(crate) struct MsgHdr {
    pub(crate) name: u64,
    pub(crate) namelen: u32,
    pub(crate) iov: u64,
    pub(crate) iovlen: u64,
    pub(crate) controllen: u64,
}
/// A socket's `st_mode`: a socket every user may use, as Linux gives one with no file.
const SOCKET_MODE: u32 = 0o140000 | 0o777;
/// What `shutdown` closed of a socket: its reading side, its writing side.
pub(crate) const SHUT_READ: u8 = 1;
pub(crate) const SHUT_WRITE: u8 = 2;
/// Broken pipe: a write to a side `shutdown` closed.
const EPIPE: i64 = 32;
/// `getsockopt`'s socket level and the options a pair answers.
const SOL_SOCKET: u64 = 1;
const SO_TYPE: u64 = 3;
const SO_ERROR: u64 = 4;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_ACCEPTCONN: u64 = 30;
const SO_DOMAIN: u64 = 39;
/// Protocol not available: an option a pair does not answer.
const ENOPROTOOPT: i64 = 92;
/// What `getsockname` writes for a socket with no name: its family, `AF_UNIX`, and no path.
const UNNAMED_LEN: u32 = 2;

impl<'a, M: Memory> Sentry<'a, M> {
    /// `socketpair`: two connected sockets, whose descriptors are written at `out`.
    pub(crate) fn socketpair(&mut self, domain: u64, kind: u64, protocol: u64, out: u64) -> i64 {
        if domain != AF_UNIX {
            return -errno::EAFNOSUPPORT;
        }
        if kind & !(SOCK_TYPE | O_CLOEXEC | O_NONBLOCK) != 0 {
            return -errno::EINVAL;
        }
        if !matches!(kind & SOCK_TYPE, SOCK_STREAM | SOCK_SEQPACKET) {
            return -errno::ESOCKTNOSUPPORT;
        }
        if protocol != 0 {
            return -errno::EPROTONOSUPPORT;
        }
        if self.mem.bytes_mut(out, 8).is_none() {
            return -errno::EFAULT;
        }
        let Some((a_to_b, b_to_a)) = self.two_free_pipes() else {
            return -ENFILE;
        };
        let free_fds = self.free_fds();
        let free_descs = self.free_descs();
        if free_fds < 2 || free_descs < 2 {
            return -errno::EMFILE;
        }
        if !self.mem.back_pipe(a_to_b) || !self.mem.back_pipe(b_to_a) {
            return -errno::ENOMEM;
        }
        self.start_pipe(a_to_b);
        self.start_pipe(b_to_a);
        // The first reads what the second writes, and the other way round.
        let ends = [(b_to_a, a_to_b), (a_to_b, b_to_a)];
        let mut fds = [0i32; 2];
        for (i, (rx, tx)) in ends.into_iter().enumerate() {
            let Ok(fd) = self.install(Slot::Socket {
                local: None,
                rx: rx as u16,
                tx: tx as u16,
                shut: 0,
            }) else {
                return -errno::EMFILE;
            };
            if kind & O_NONBLOCK != 0
                && let Some(d) = self.desc_index(fd as u64)
                && let Some(desc) = self.desc_at_mut(d)
            {
                desc.nonblock = true;
            }
            self.mark_cloexec(fd as i64, kind & O_CLOEXEC != 0);
            fds[i] = fd as i32;
        }
        if let Some(bytes) = self.mem.bytes_mut(out, 8) {
            bytes[..4].copy_from_slice(&fds[0].to_le_bytes());
            bytes[4..].copy_from_slice(&fds[1].to_le_bytes());
        }
        0
    }

    /// A call on a socket, description `d`, that reads pipe `rx` and writes pipe `tx`, with what
    /// `shutdown` closed of it.
    pub(crate) fn on_socket(
        &mut self,
        d: usize,
        (rx, tx, shut): (usize, usize, u8),
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        // A side that `shutdown` closed reads its end and refuses a write.
        let read_shut = shut & SHUT_READ != 0;
        let write_shut = shut & SHUT_WRITE != 0;
        Some(match nr {
            nr::READ | nr::RECVFROM if read_shut => Step::Return(0),
            nr::WRITE | nr::WRITEV if write_shut => self.write_shut(true),
            nr::SENDTO if write_shut => self.write_shut(a[3] & MSG_NOSIGNAL == 0),
            nr::SHUTDOWN => Step::Return(self.shutdown(d, a[1])),
            nr::READ => self.pipe_read(rx, nonblock, a[1], a[2]),
            nr::WRITE => self.pipe_write(tx, nonblock, Pieces::One(a[1], a[2]), true),
            nr::WRITEV if a[2] > UIO_MAXIOV => Step::Return(-errno::EINVAL),
            nr::WRITEV => self.pipe_write(tx, nonblock, Pieces::Vector(a[1], a[2]), true),
            nr::RECVFROM => {
                if a[3] & !MSG_DONTWAIT != 0 {
                    return Some(Step::Return(-errno::ENOTSUP));
                }
                let step = self.pipe_read(rx, nonblock || a[3] & MSG_DONTWAIT != 0, a[1], a[2]);
                // The peer of a pair has no name: a given address length is set to 0.
                match step {
                    Step::Return(n) if n >= 0 && a[4] != 0 && a[5] != 0 => {
                        match self.mem.bytes_mut(a[5], 4) {
                            Some(len) => len.copy_from_slice(&0u32.to_le_bytes()),
                            None => return Some(Step::Return(-errno::EFAULT)),
                        }
                        step
                    }
                    _ => step,
                }
            }
            nr::SENDTO => {
                if a[3] & !(MSG_DONTWAIT | MSG_NOSIGNAL) != 0 {
                    return Some(Step::Return(-errno::ENOTSUP));
                }
                if a[5] != 0 {
                    return Some(Step::Return(-errno::EISCONN));
                }
                let nonblock = nonblock || a[3] & MSG_DONTWAIT != 0;
                self.pipe_write(
                    tx,
                    nonblock,
                    Pieces::One(a[1], a[2]),
                    a[3] & MSG_NOSIGNAL == 0,
                )
            }
            nr::RECVMSG => self.socket_recvmsg(rx, read_shut, nonblock, a[1], a[2]),
            nr::SENDMSG => self.socket_sendmsg(tx, write_shut, nonblock, a[1], a[2]),
            nr::BIND | nr::LISTEN | nr::ACCEPT | nr::ACCEPT4 => Step::Return(-errno::EINVAL),
            nr::CONNECT => Step::Return(-errno::EISCONN),
            nr::GETSOCKNAME | nr::GETPEERNAME => {
                let Some(Slot::Socket {
                    local: Some(id), ..
                }) = self.desc_at(d).map(|d| d.slot)
                else {
                    return Some(Step::Return(self.unnamed(a[1], a[2])));
                };
                Step::Return(self.peer_name(id, nr == nr::GETPEERNAME, a[1], a[2]))
            }
            nr::GETSOCKOPT => {
                let local = match self.desc_at(d).map(|d| d.slot) {
                    Some(Slot::Socket { local, .. }) => local,
                    _ => None,
                };
                Step::Return(self.getsockopt(local, a[1], a[2], a[3], a[4]))
            }
            nr::SETSOCKOPT => match self.mem.bytes(a[3], a[4].min(16) as usize) {
                Some(_) => Step::Return(0),
                None => Step::Return(-errno::EFAULT),
            },
            _ => return self.on_fifo(nr, a, self.pipes_waiting(rx), SOCKET_MODE),
        })
    }

    /// Reads a Linux aarch64 `struct msghdr` at `ptr`.
    pub(crate) fn read_msghdr(&self, ptr: u64) -> Result<MsgHdr, i64> {
        let b = self.mem.bytes(ptr, MSGHDR_SIZE).ok_or(errno::EFAULT)?;
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap_or_default());
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap_or_default());
        Ok(MsgHdr {
            name: u64_at(0),
            namelen: u32_at(8),
            iov: u64_at(16),
            iovlen: u64_at(24),
            controllen: u64_at(40),
        })
    }

    /// Writes the output fields of `struct msghdr` after a successful `recvmsg` with no peer
    /// address and no ancillary control messages.
    pub(crate) fn finish_recvmsg(&mut self, ptr: u64, hdr: MsgHdr) -> Result<(), i64> {
        let out = self.mem.bytes_mut(ptr, MSGHDR_SIZE).ok_or(errno::EFAULT)?;
        if hdr.name != 0 {
            out[8..12].copy_from_slice(&0u32.to_le_bytes());
        }
        out[40..48].copy_from_slice(&0u64.to_le_bytes());
        out[48..52].copy_from_slice(&0u32.to_le_bytes());
        Ok(())
    }

    fn socket_recvmsg(
        &mut self,
        rx: usize,
        read_shut: bool,
        nonblock: bool,
        msg_ptr: u64,
        flags: u64,
    ) -> Step {
        if flags & !(MSG_PEEK | MSG_DONTWAIT | MSG_NOSIGNAL | MSG_CMSG_CLOEXEC) != 0 {
            return Step::Return(-errno::ENOTSUP);
        }
        let hdr = match self.read_msghdr(msg_ptr) {
            Ok(h) => h,
            Err(e) => return Step::Return(-e),
        };
        if hdr.iovlen > UIO_MAXIOV {
            return Step::Return(-errno::EINVAL);
        }
        if read_shut {
            return match self.finish_recvmsg(msg_ptr, hdr) {
                Ok(()) => Step::Return(0),
                Err(e) => Step::Return(-e),
            };
        }
        let step = self.pipe_read_pieces(
            rx,
            nonblock || flags & MSG_DONTWAIT != 0,
            Pieces::Vector(hdr.iov, hdr.iovlen),
            flags & MSG_PEEK != 0,
        );
        match step {
            Step::Return(n) if n >= 0 => match self.finish_recvmsg(msg_ptr, hdr) {
                Ok(()) => Step::Return(n),
                Err(e) => Step::Return(-e),
            },
            other => other,
        }
    }

    fn socket_sendmsg(
        &mut self,
        tx: usize,
        write_shut: bool,
        nonblock: bool,
        msg_ptr: u64,
        flags: u64,
    ) -> Step {
        if flags & !(MSG_DONTWAIT | MSG_NOSIGNAL) != 0 {
            return Step::Return(-errno::ENOTSUP);
        }
        let hdr = match self.read_msghdr(msg_ptr) {
            Ok(h) => h,
            Err(e) => return Step::Return(-e),
        };
        if hdr.controllen != 0 {
            return Step::Return(-errno::ENOTSUP);
        }
        if hdr.namelen != 0 {
            return Step::Return(-errno::EISCONN);
        }
        if hdr.iovlen > UIO_MAXIOV {
            return Step::Return(-errno::EINVAL);
        }
        let signal = flags & MSG_NOSIGNAL == 0;
        if write_shut {
            return self.write_shut(signal);
        }
        self.pipe_write(
            tx,
            nonblock || flags & MSG_DONTWAIT != 0,
            Pieces::Vector(hdr.iov, hdr.iovlen),
            signal,
        )
    }

    /// A write after `shutdown` closed the writing side: `EPIPE`, after `SIGPIPE` when `signal`.
    fn write_shut(&mut self, signal: bool) -> Step {
        let answer = Step::Return(-EPIPE);
        if !signal {
            return answer;
        }
        self.raise(crate::signal::SIGPIPE).unwrap_or(answer)
    }

    /// `shutdown` of the socket that is description `d`: `SHUT_RD` closes its reading
    /// side, so it reads its end and its peer's writes break; `SHUT_WR` its writing side, so its
    /// peer reads its end; `SHUT_RDWR` both. A side closed twice changes nothing more.
    fn shutdown(&mut self, d: usize, how: u64) -> i64 {
        let close = match how {
            0 => SHUT_READ,
            1 => SHUT_WRITE,
            2 => SHUT_READ | SHUT_WRITE,
            _ => return -errno::EINVAL,
        };
        let Some(Slot::Socket {
            rx,
            tx,
            shut,
            local,
        }) = self.desc_at(d).map(|desc| desc.slot)
        else {
            return -errno::EBADF;
        };
        let new = close & !shut;
        if new & SHUT_READ != 0 {
            self.pipe_end_closed(usize::from(rx), false);
        }
        if new & SHUT_WRITE != 0 {
            self.pipe_end_closed(usize::from(tx), true);
        }
        if let Some(desc) = self.desc_at_mut(d) {
            desc.slot = Slot::Socket {
                local,
                rx,
                tx,
                shut: shut | close,
            };
        }
        0
    }

    /// A socket's description closed for the last time: the ends `shutdown` left open close.
    pub(crate) fn socket_closed(&mut self, rx: u16, tx: u16, shut: u8) {
        if shut & SHUT_READ == 0 {
            self.pipe_end_closed(usize::from(rx), false);
        }
        if shut & SHUT_WRITE == 0 {
            self.pipe_end_closed(usize::from(tx), true);
        }
    }

    /// `getsockopt` of a socket at the socket level: the buffer sizes, which are a
    /// pipe's, and no pending error. Connected local streams also answer `SO_TYPE`, `SO_DOMAIN`,
    /// and `SO_ACCEPTCONN`. Any other option is `ENOPROTOOPT`.
    fn getsockopt(
        &mut self,
        local: Option<u8>,
        level: u64,
        name: u64,
        value: u64,
        len: u64,
    ) -> i64 {
        if level != SOL_SOCKET {
            return -ENOPROTOOPT;
        }
        let answer: i32 = match name {
            SO_ERROR => 0,
            SO_SNDBUF | SO_RCVBUF => crate::PIPE_SIZE as i32,
            SO_TYPE if local.is_some() => SOCK_STREAM as i32,
            SO_DOMAIN if local.is_some() => {
                i32::from(self.peers[local.unwrap_or(0) as usize].domain())
            }
            SO_ACCEPTCONN if local.is_some() => 0,
            _ => return -ENOPROTOOPT,
        };
        let Some(given) = self.mem.bytes(len, 4) else {
            return -errno::EFAULT;
        };
        let room = i32::from_le_bytes(given.try_into().unwrap_or_default());
        if room < 0 {
            return -errno::EINVAL;
        }
        let bytes = answer.to_le_bytes();
        let n = (room as usize).min(bytes.len());
        match self.mem.bytes_mut(value, n) {
            Some(out) => out.copy_from_slice(&bytes[..n]),
            None => return -errno::EFAULT,
        }
        match self.mem.bytes_mut(len, 4) {
            Some(out) => out.copy_from_slice(&(n as u32).to_le_bytes()),
            None => return -errno::EFAULT,
        }
        0
    }

    /// `getsockname` and `getpeername` of a socket with no name: the family, and a length of 2.
    fn unnamed(&mut self, addr: u64, len: u64) -> i64 {
        let Some(given) = self.mem.bytes(len, 4) else {
            return -errno::EFAULT;
        };
        let room = u32::from_le_bytes(given.try_into().unwrap_or_default()) as usize;
        let family = (AF_UNIX as u16).to_le_bytes();
        let n = room.min(family.len());
        match self.mem.bytes_mut(addr, n) {
            Some(out) => out.copy_from_slice(&family[..n]),
            None => return -errno::EFAULT,
        }
        match self.mem.bytes_mut(len, 4) {
            Some(out) => out.copy_from_slice(&UNNAMED_LEN.to_le_bytes()),
            None => return -errno::EFAULT,
        }
        0
    }

    /// The `poll` events of a socket, readable, writable and hung up: readable with
    /// bytes or with the peer gone (a read answers 0), writable with room, hung up with the peer
    /// gone.
    pub(crate) fn socket_events(&self, rx: usize, tx: usize, shut: u8) -> (bool, bool, bool) {
        let (readable, _, peer_gone) = self.pipe_events(rx, false);
        let (_, writable, _) = self.pipe_events(tx, true);
        // A reading side closed by `shutdown` reads its end at once.
        let read_shut = shut & SHUT_READ != 0;
        let hung_up = peer_gone || shut == SHUT_READ | SHUT_WRITE;
        (readable || peer_gone || read_shut, writable, hung_up)
    }
}

/// Too many open files in the system: every pipe is in use.
const ENFILE: i64 = 23;
