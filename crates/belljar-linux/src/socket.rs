//! A pair of connected sockets (ADR 0041): `socketpair` of `AF_UNIX`, `SOCK_STREAM` or
//! `SOCK_SEQPACKET`. Each direction is a pipe (ADR 0033), so a socket reads, writes, waits, is
//! polled and ends as a pipe does: a read of a pair whose peer closed is 0, a write to it is
//! `EPIPE` after `SIGPIPE`. What is not a pipe's is here: the creation, `recvfrom` and `sendto`
//! of a connected socket, its stat and its (empty) name.
//!
//! Message boundaries of `SOCK_SEQPACKET` are not kept: both types carry a stream of bytes.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::pipe::{Pieces, UIO_MAXIOV};
use crate::{Memory, Sentry, Slot, Step, errno, nr};

/// `AF_UNIX`, also `AF_LOCAL`.
const AF_UNIX: u64 = 1;
/// `SOCK_STREAM` and `SOCK_SEQPACKET`; the type's flags are above its low four bits.
const SOCK_STREAM: u64 = 1;
const SOCK_SEQPACKET: u64 = 5;
const SOCK_TYPE: u64 = 0xf;
/// `recvfrom` and `sendto` flags this world carries: `MSG_DONTWAIT` and, for a send,
/// `MSG_NOSIGNAL`.
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
/// A socket's `st_mode`: a socket every user may use, as Linux gives one with no file.
const SOCKET_MODE: u32 = 0o140000 | 0o777;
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
        let free_fds = self.fds.iter().filter(|f| f.is_none()).count();
        let free_descs = self.descs.iter().filter(|d| d.is_none()).count();
        if free_fds < 2 || free_descs < 2 {
            return -errno::EMFILE;
        }
        if !self.mem.back_pipes() {
            return -errno::ENOMEM;
        }
        self.start_pipe(a_to_b);
        self.start_pipe(b_to_a);
        // The first reads what the second writes, and the other way round.
        let ends = [(b_to_a, a_to_b), (a_to_b, b_to_a)];
        let mut fds = [0i32; 2];
        for (i, (rx, tx)) in ends.into_iter().enumerate() {
            let Ok(fd) = self.install(Slot::Socket {
                rx: rx as u8,
                tx: tx as u8,
            }) else {
                return -errno::EMFILE;
            };
            if kind & O_NONBLOCK != 0
                && let Some(d) = self.desc_index(fd as u64)
                && let Some(desc) = self.descs[d].as_mut()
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

    /// A call on a socket that reads pipe `rx` and writes pipe `tx`.
    pub(crate) fn on_socket(
        &mut self,
        rx: usize,
        tx: usize,
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        Some(match nr {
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
            nr::GETSOCKNAME | nr::GETPEERNAME => Step::Return(self.unnamed(a[1], a[2])),
            _ => return self.on_fifo(nr, a, self.pipes_waiting(rx), SOCKET_MODE),
        })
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

    /// The `poll` events of a socket (ADR 0041), readable, writable and hung up: readable with
    /// bytes or with the peer gone (a read answers 0), writable with room, hung up with the peer
    /// gone.
    pub(crate) fn socket_events(&self, rx: usize, tx: usize) -> (bool, bool, bool) {
        let (readable, _, peer_gone) = self.pipe_events(rx, false);
        let (_, writable, _) = self.pipe_events(tx, true);
        (readable || peer_gone, writable, peer_gone)
    }
}

/// Too many open files in the system: every pipe is in use.
const ENFILE: i64 = 23;
