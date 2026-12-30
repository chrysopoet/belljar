//! Sockets whose connections leave the world (ADR nz4h). A program's `socket` of `AF_INET`,
//! `AF_INET6` or `AF_UNIX` makes a link: a descriptor whose connection the host carries over a
//! stream the caller's boundary port gave. The sentry keeps the descriptor and its state; the host
//! does each read, write and readiness check on the host's stream, never waiting, and the sentry
//! waits on the host as it waits for a pipe. External links require a port. A local
//! Unix stream starts here and connects through the layer (ADR em46).

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::{Memory, Sentry, Slot, Step, errno};

/// The links a world may have at once: a bit each in a word.
pub const LINKS: usize = 64;

/// The host's link calls, by number: what [`Memory::host_link`] asks.
pub mod op {
    /// `[id, sockaddr, len]`: connects link `id` to the program's address, through the port.
    pub const CONNECT: u64 = 0;
    /// `[id, buf, len, flags]`: reads into the program's buffer, never waiting.
    pub const RECV: u64 = 1;
    /// `[id, buf, len, flags]`: writes the program's buffer, never waiting.
    pub const SEND: u64 = 2;
    /// `[id, iov, count]`: writes the program's `iovec` table, never waiting.
    pub const WRITEV: u64 = 3;
    /// `[id, how]`: shuts down a side.
    pub const SHUTDOWN: u64 = 4;
    /// `[id]`: closes the host's stream.
    pub const CLOSE: u64 = 5;
    /// `[id, events]`: what the host's stream is ready for now, in `poll`'s bits.
    pub const READY: u64 = 6;
    /// `[id]`: the bytes waiting to be read.
    pub const WAITING: u64 = 7;
    /// `[id, sockaddr, lenp]`: writes the address the program connected to.
    pub const PEERNAME: u64 = 8;
    /// `[id, sockaddr, lenp]`: writes the link's own address, a loopback one of its family.
    pub const SOCKNAME: u64 = 9;
    /// `[read, write, word, value, timeout]`: waits until a link of `read` is readable, one of
    /// `write` writable, the word moves from `value`, or the timeout; the blocking step's call.
    pub const WAIT: u64 = 10;
    /// `[id, arg, call]`: a terminal call of [`crate::terminal::termios_op`] (ADR hku3).
    pub const TERMIOS: u64 = 11;
    /// `[id, buf, call]`: a window size call of [`crate::terminal::winsize_op`] (ADR hku3).
    pub const WINSIZE: u64 = 12;
}

/// The family of a link that is a stream of the host but not a socket, such as a pipe the caller
/// gave for a standard stream (ADR hf8d): it answers what a pipe answers.
pub(crate) const NOT_A_SOCKET: u8 = 0;
/// The family of a link that is a terminal of the host (ADR hku3): it answers what a pipe answers,
/// and the terminal's own calls.
pub(crate) const TERMINAL: u8 = 0xfe;
/// A terminal's `st_mode`: a character device, as a Linux pseudo-terminal is.
const TERMINAL_MODE: u32 = 0o020000 | 0o620;
/// The families a link takes.
const AF_UNIX: u64 = 1;
const AF_INET: u64 = 2;
const AF_INET6: u64 = 10;
/// `SOCK_STREAM`, and the low bits of a socket type.
const SOCK_STREAM: u64 = 1;
const SOCK_TYPE: u64 = 0xf;
/// `IPPROTO_TCP`.
const IPPROTO_TCP: u64 = 6;
/// `recvfrom` and `sendto` flags: `MSG_PEEK`, `MSG_DONTWAIT`, `MSG_NOSIGNAL`.
const MSG_PEEK: u64 = 0x2;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
/// `getsockopt` and `setsockopt` levels and the options a link answers.
const SOL_SOCKET: u64 = 1;
const SO_TYPE: u64 = 3;
const SO_ERROR: u64 = 4;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_DOMAIN: u64 = 39;
/// The size a link reports for its buffers.
const BUFFER: u32 = 212_992;
/// What `shutdown` closed: the reading side, the writing side.
const SHUT_READ: u8 = 1;
const SHUT_WRITE: u8 = 2;
/// `poll`'s bits.
const POLLIN: u32 = 0x1;
const POLLOUT: u32 = 0x4;
const POLLHUP: u32 = 0x10;
/// A socket's `st_mode`.
const SOCKET_MODE: u32 = 0o140000 | 0o777;
/// `ioctl` requests a link answers.
const FIONREAD: u64 = 0x541b;
/// Errors of a link that are not in the crate's table.
const EPIPE: i64 = 32;
const ENOTSOCK: i64 = 88;
const ENOTCONN: i64 = 107;
const EISCONN: i64 = 106;
const ENOPROTOOPT: i64 = 92;
const EAFNOSUPPORT: i64 = 97;
const ESOCKTNOSUPPORT: i64 = 94;
const EPROTONOSUPPORT: i64 = 93;

/// The links: which are in use, and each one's change counter, which moves when a read or a
/// write finds nothing to do, so an edge-triggered epoll entry reports the link again.
pub(crate) struct Links {
    pub(crate) used: u64,
    pub(crate) seq: [u32; LINKS],
    pub(crate) next_port: u16,
    pub(crate) peer_used: [u64; crate::unix::LOCAL_PEERS / 64],
    /// The links a waiting `poll` asked about, to read and to write, while it is answered.
    interest: core::cell::Cell<(u64, u64)>,
}

impl Links {
    pub(crate) const fn new() -> Links {
        Links {
            used: 0,
            seq: [0; LINKS],
            next_port: 0,
            peer_used: [0; crate::unix::LOCAL_PEERS / 64],
            interest: core::cell::Cell::new((0, 0)),
        }
    }
}

fn bit(id: u8) -> u64 {
    1u64 << id
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// External streams require a port. A writable world (with a layer) also supports local Unix
    /// streams and in-guest loopback TCP (`AF_INET`/`AF_INET6`) without a boundary port.
    pub(crate) fn link_socket(&mut self, domain: u64, kind: u64, protocol: u64) -> i64 {
        if !self.mem.boundary_open() && self.layer.is_none() {
            return -errno::EACCES;
        }
        if !matches!(domain, AF_UNIX | AF_INET | AF_INET6) {
            return -EAFNOSUPPORT;
        }
        if kind & !(SOCK_TYPE | O_CLOEXEC | O_NONBLOCK) != 0 {
            return -errno::EINVAL;
        }
        if kind & SOCK_TYPE != SOCK_STREAM {
            return -ESOCKTNOSUPPORT;
        }
        let tcp = domain != AF_UNIX && protocol == IPPROTO_TCP;
        if protocol != 0 && !tcp {
            return -EPROTONOSUPPORT;
        }
        let free = !self.links.used;
        if free == 0 {
            return -errno::EMFILE;
        }
        let id = free.trailing_zeros() as u8;
        let Ok(fd) = self.install(Slot::Link {
            id,
            domain: domain as u8,
            connected: false,
            shut: 0,
        }) else {
            return -errno::EMFILE;
        };
        self.links.used |= bit(id);
        self.unix[id as usize] = crate::unix::Endpoint::for_domain(domain as u8);
        self.links.seq[usize::from(id)] = 0;
        if kind & O_NONBLOCK != 0
            && let Some(desc) = self.desc_index(fd as u64).and_then(|d| self.desc_at_mut(d))
        {
            desc.nonblock = true;
        }
        self.mark_cloexec(fd as i64, kind & O_CLOEXEC != 0);
        fd as i64
    }

    /// Makes standard streams of the first process links the caller gave (ADR hf8d): each of
    /// descriptors 0 to 2 whose bit is in `links` is link 0 to 2, connected, a socket when its bit
    /// is in `sockets` too, and a terminal when it is in `terminals` (ADR hku3). Called once,
    /// before the program runs.
    pub fn with_standard_links(&mut self, links: u8, sockets: u8, terminals: u8) {
        for n in 0..3u8 {
            if links & (1 << n) == 0 {
                continue;
            }
            let domain = if sockets & (1 << n) != 0 {
                AF_UNIX as u8
            } else if terminals & (1 << n) != 0 {
                TERMINAL
            } else {
                NOT_A_SOCKET
            };
            if let Some(desc) = self.desc_at_mut(usize::from(n)) {
                desc.slot = Slot::Link {
                    id: n,
                    domain,
                    connected: true,
                    shut: 0,
                };
                self.links.used |= bit(n);
                self.unix[n as usize] = crate::unix::Endpoint::EMPTY;
            }
        }
    }

    /// The last descriptor of link `id` closed: local endpoints release their pipes; host streams
    /// ask the host to close.
    pub(crate) fn link_closed(&mut self, id: u8) {
        if self.unix[id as usize].bound() || !self.mem.boundary_open() {
            self.release_local(id);
            return;
        }
        self.mem.host_link(op::CLOSE, [u64::from(id), 0, 0, 0, 0]);
        self.links.used &= !bit(id);
        self.unix[id as usize] = crate::unix::Endpoint::EMPTY;
    }

    /// `connect` on description `d`, link `id` of `domain`.
    fn link_connect(&mut self, d: usize, id: u8, domain: u8, addr: u64, len: u64) -> i64 {
        if !(2..=128).contains(&len) {
            return -errno::EINVAL;
        }
        let Some(family) = self.mem.bytes(addr, 2) else {
            return -errno::EFAULT;
        };
        if u64::from(u16::from_le_bytes([family[0], family[1]])) != u64::from(domain) {
            return -EAFNOSUPPORT;
        }
        let answer = self
            .mem
            .host_link(op::CONNECT, [u64::from(id), addr, len, 0, 0]);
        if answer == 0
            && let Some(Slot::Link { connected, .. }) =
                self.desc_at_mut(d).map(|desc| &mut desc.slot)
        {
            *connected = true;
        }
        answer
    }

    /// Waits on the host until link `id` is ready to read (or to write), or anything a `poll`
    /// waits for moves, then the call is asked again.
    fn link_block(&mut self, id: u8, write: bool) -> Step {
        let (read, written) = match write {
            false => (bit(id), 0),
            true => (0, bit(id)),
        };
        self.links.interest.set((read, written));
        self.link_wait(None)
    }

    /// The blocking step of a wait that involves links: the poll word's wait, with the links that
    /// were asked about.
    pub(crate) fn link_wait(&mut self, timeout_ns: Option<u64>) -> Step {
        let (read, write) = self.links.interest.take();
        match self.poll_wait(timeout_ns) {
            Step::Block(wait) => Step::BlockLinks { wait, read, write },
            other => other,
        }
    }

    /// Whether a `poll` being answered asked about a link, so its wait must watch the host.
    pub(crate) fn poll_has_links(&self) -> bool {
        let (r, w) = self.links.interest.get();
        r | w != 0
    }

    /// Forgets the links a `poll` asked about, as a new `poll` starts.
    pub(crate) fn forget_link_interest(&self) {
        self.links.interest.set((0, 0));
    }

    /// What link `id` is ready for, of `asked`, and notes it for a wait.
    pub(crate) fn link_events(&self, id: u8, connected: bool, shut: u8, asked: u32) -> u32 {
        let (mut r, mut w) = self.links.interest.get();
        if asked & POLLIN != 0 {
            r |= bit(id);
        }
        if asked & POLLOUT != 0 {
            w |= bit(id);
        }
        self.links.interest.set((r, w));
        if !connected {
            // An unconnected stream socket: writable and hung up, as Linux gives.
            return (asked & POLLOUT) | POLLHUP;
        }
        let ready = self
            .mem
            .host_link(op::READY, [u64::from(id), u64::from(asked), 0, 0, 0]);
        let mut ready = if ready < 0 { POLLHUP } else { ready as u32 };
        if shut & SHUT_READ != 0 {
            ready |= asked & POLLIN;
        }
        ready
    }

    /// Link `id` found nothing to do, or took all there was: its change counter moves on, so an
    /// edge-triggered entry reports it again, and a thread that waits in epoll on it looks again,
    /// and then watches it.
    fn link_edge(&mut self, id: u8) {
        self.links.seq[usize::from(id)] = self.links.seq[usize::from(id)].wrapping_add(1);
        self.any_changed();
    }

    /// The bytes an `iovec` table of `count` entries at `iov` names, or 0 when it cannot be read.
    fn iov_total(&self, iov: u64, count: u64) -> u64 {
        let Some(table) = self.mem.bytes(iov, (count.min(1024) * 16) as usize) else {
            return 0;
        };
        table
            .as_chunks::<16>()
            .0
            .iter()
            .map(|e| u64::from_le_bytes(e[8..16].try_into().unwrap_or_default()))
            .fold(0u64, u64::saturating_add)
    }

    /// Stops a wait watching link `id` for what it is `ready` for already, which an edge-triggered
    /// entry has reported.
    pub(crate) fn link_quiet(&self, id: u8, ready: u32) {
        let (mut r, mut w) = self.links.interest.get();
        if ready & POLLIN != 0 {
            r &= !bit(id);
        }
        if ready & POLLOUT != 0 {
            w &= !bit(id);
        }
        self.links.interest.set((r, w));
    }

    /// The change counter of link `id`, for an edge-triggered entry.
    pub(crate) fn link_seq(&self, id: u8) -> u32 {
        self.links.seq[usize::from(id)]
    }

    /// A call on a link, description `d`; `None` for one the ordinary paths answer.
    pub(crate) fn on_link(
        &mut self,
        d: usize,
        (id, domain, connected, shut): (u8, u8, bool, u8),
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        use crate::nr;
        let host = |s: &Self, call, args: [u64; 5]| s.mem.host_link(call, args);
        let ident = u64::from(id);
        let socket = !matches!(domain, NOT_A_SOCKET | TERMINAL);
        let local_family = (u64::from(domain) == AF_UNIX && self.layer.is_some())
            || matches!(u64::from(domain), AF_INET | AF_INET6);
        if local_family
            && !connected
            && let Some(step) = self.local_call(id, domain, d, nonblock, nr, a)
        {
            return Some(step);
        }
        let mode = match domain {
            TERMINAL => TERMINAL_MODE,
            _ if socket => SOCKET_MODE,
            _ => crate::fd::FIFO_MODE,
        };
        if domain == TERMINAL
            && nr == nr::IOCTL
            && let Some(answer) = self.terminal_ioctl(id, a[1], a[2])
        {
            return Some(Step::Return(answer));
        }
        // A terminal's `stat` is its name's, so `ttyname` finds `/dev/pts/0` is this terminal.
        if domain == TERMINAL
            && (nr == nr::FSTAT
                || (nr == nr::NEWFSTATAT
                    && a[3] & crate::flags::AT_EMPTY_PATH != 0
                    && self.mem.bytes(a[1], 1) == Some(&[0][..])))
        {
            let buf = if nr == nr::FSTAT { a[1] } else { a[2] };
            return Some(Step::Return(self.write_terminal_stat(buf)));
        }
        Some(Step::Return(match nr {
            nr::CONNECT
            | nr::RECVFROM
            | nr::SENDTO
            | nr::RECVMSG
            | nr::SENDMSG
            | nr::SHUTDOWN
            | nr::GETPEERNAME
            | nr::GETSOCKNAME
            | nr::GETSOCKOPT
            | nr::SETSOCKOPT
                if !socket =>
            {
                -ENOTSOCK
            }
            nr::CONNECT if connected => -EISCONN,
            nr::CONNECT => self.link_connect(d, id, domain, a[1], a[2]),
            _ if !connected
                && matches!(
                    nr,
                    nr::READ
                        | nr::WRITE
                        | nr::WRITEV
                        | nr::RECVFROM
                        | nr::SENDTO
                        | nr::RECVMSG
                        | nr::SENDMSG
                ) =>
            {
                -ENOTCONN
            }
            nr::READ | nr::RECVFROM => {
                let flags = if nr == nr::READ { 0 } else { a[3] };
                if shut & SHUT_READ != 0 {
                    return Some(Step::Return(0));
                }
                let got = host(self, op::RECV, [ident, a[1], a[2], flags & MSG_PEEK, 0]);
                if got == -errno::EAGAIN {
                    self.link_edge(id);
                    if nonblock || flags & MSG_DONTWAIT != 0 {
                        return Some(Step::Return(-errno::EAGAIN));
                    }
                    return Some(self.link_block(id, false));
                }
                // A read shorter than asked took what was there, so the next data is an edge, as
                // Linux reports it: a runtime waits for it without reading until `EAGAIN`.
                if got >= 0 && (got as u64) < a[2] {
                    self.link_edge(id);
                }
                got
            }
            nr::WRITE | nr::WRITEV | nr::SENDTO => {
                let flags = if nr == nr::SENDTO { a[3] } else { 0 };
                let signal = flags & MSG_NOSIGNAL == 0;
                if shut & SHUT_WRITE != 0 {
                    return Some(self.link_broken(signal));
                }
                let sent = match nr {
                    nr::WRITEV => host(self, op::WRITEV, [ident, a[1], a[2], 0, 0]),
                    _ => host(self, op::SEND, [ident, a[1], a[2], 0, 0]),
                };
                if sent == -errno::EAGAIN {
                    self.link_edge(id);
                    if nonblock || flags & MSG_DONTWAIT != 0 {
                        return Some(Step::Return(-errno::EAGAIN));
                    }
                    return Some(self.link_block(id, true));
                }
                if sent == -EPIPE {
                    return Some(self.link_broken(signal));
                }
                // A write shorter than asked filled the stream: room made later is an edge.
                let asked = match nr {
                    nr::WRITEV => self.iov_total(a[1], a[2]),
                    _ => a[2],
                };
                if sent >= 0 && (sent as u64) < asked {
                    self.link_edge(id);
                }
                sent
            }
            nr::RECVMSG => {
                let flags = a[2];
                let hdr = match self.read_msghdr(a[1]) {
                    Ok(h) => h,
                    Err(e) => return Some(Step::Return(-e)),
                };
                if hdr.iovlen > crate::pipe::UIO_MAXIOV {
                    return Some(Step::Return(-errno::EINVAL));
                }
                if shut & SHUT_READ != 0 {
                    return Some(Step::Return(match self.finish_recvmsg(a[1], hdr) {
                        Ok(()) => 0,
                        Err(e) => -e,
                    }));
                }
                // Find the first non-empty iovec to receive into.
                let mut target = None;
                for i in 0..hdr.iovlen {
                    let Some(entry) = self.mem.bytes(hdr.iov + i * 16, 16) else {
                        return Some(Step::Return(-errno::EFAULT));
                    };
                    let base = u64::from_le_bytes(entry[0..8].try_into().unwrap_or_default());
                    let len = u64::from_le_bytes(entry[8..16].try_into().unwrap_or_default());
                    if len > 0 {
                        target = Some((base, len));
                        break;
                    }
                }
                let Some((base, len)) = target else {
                    return Some(Step::Return(match self.finish_recvmsg(a[1], hdr) {
                        Ok(()) => 0,
                        Err(e) => -e,
                    }));
                };
                let got = host(self, op::RECV, [ident, base, len, flags & MSG_PEEK, 0]);
                if got == -errno::EAGAIN {
                    self.link_edge(id);
                    if nonblock || flags & MSG_DONTWAIT != 0 {
                        return Some(Step::Return(-errno::EAGAIN));
                    }
                    return Some(self.link_block(id, false));
                }
                if got >= 0 {
                    if (got as u64) < len {
                        self.link_edge(id);
                    }
                    if let Err(e) = self.finish_recvmsg(a[1], hdr) {
                        return Some(Step::Return(-e));
                    }
                }
                got
            }
            nr::SENDMSG => {
                let flags = a[2];
                let hdr = match self.read_msghdr(a[1]) {
                    Ok(h) => h,
                    Err(e) => return Some(Step::Return(-e)),
                };
                if hdr.controllen != 0 {
                    return Some(Step::Return(-errno::ENOTSUP));
                }
                if hdr.namelen != 0 {
                    return Some(Step::Return(-EISCONN));
                }
                if hdr.iovlen > crate::pipe::UIO_MAXIOV {
                    return Some(Step::Return(-errno::EINVAL));
                }
                let signal = flags & MSG_NOSIGNAL == 0;
                if shut & SHUT_WRITE != 0 {
                    return Some(self.link_broken(signal));
                }
                let sent = host(self, op::WRITEV, [ident, hdr.iov, hdr.iovlen, 0, 0]);
                if sent == -errno::EAGAIN {
                    self.link_edge(id);
                    if nonblock || flags & MSG_DONTWAIT != 0 {
                        return Some(Step::Return(-errno::EAGAIN));
                    }
                    return Some(self.link_block(id, true));
                }
                if sent == -EPIPE {
                    return Some(self.link_broken(signal));
                }
                let asked = self.iov_total(hdr.iov, hdr.iovlen);
                if sent >= 0 && (sent as u64) < asked {
                    self.link_edge(id);
                }
                sent
            }
            nr::SHUTDOWN => {
                let side = match a[1] {
                    0 => SHUT_READ,
                    1 => SHUT_WRITE,
                    2 => SHUT_READ | SHUT_WRITE,
                    _ => return Some(Step::Return(-errno::EINVAL)),
                };
                if !connected {
                    return Some(Step::Return(-ENOTCONN));
                }
                if let Some(Slot::Link { shut, .. }) = self.desc_at_mut(d).map(|x| &mut x.slot) {
                    *shut |= side;
                }
                host(self, op::SHUTDOWN, [ident, a[1], 0, 0, 0])
            }
            nr::GETPEERNAME if !connected => -ENOTCONN,
            nr::GETPEERNAME => host(
                self,
                op::PEERNAME,
                [ident, a[1], a[2], u64::from(domain), 0],
            ),
            nr::GETSOCKNAME => host(
                self,
                op::SOCKNAME,
                [ident, a[1], a[2], u64::from(domain), 0],
            ),
            nr::GETSOCKOPT => self.link_getsockopt(domain, a[1], a[2], a[3], a[4]),
            nr::SETSOCKOPT => match self.mem.bytes(a[3], a[4].min(16) as usize) {
                // Every option is taken and has no effect on the host's stream.
                Some(_) => 0,
                None => -errno::EFAULT,
            },
            nr::IOCTL if a[1] == FIONREAD => {
                let waiting = match connected {
                    true => host(self, op::WAITING, [ident, 0, 0, 0, 0]),
                    false => 0,
                };
                if waiting < 0 {
                    return Some(Step::Return(waiting));
                }
                match self.mem.bytes_mut(a[2], 4) {
                    Some(out) => {
                        out.copy_from_slice(&(waiting as u32).to_le_bytes());
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            _ => return self.on_fifo(nr, a, 0, mode),
        }))
    }

    /// A write to a link whose writing side is closed: `EPIPE`, after `SIGPIPE` when `signal`.
    fn link_broken(&mut self, signal: bool) -> Step {
        let answer = Step::Return(-EPIPE);
        if signal {
            return self.raise(crate::signal::SIGPIPE).unwrap_or(answer);
        }
        answer
    }

    /// `getsockopt` of a link: its type, its family, no pending error and its buffers' size.
    fn link_getsockopt(&mut self, domain: u8, level: u64, name: u64, out: u64, lenp: u64) -> i64 {
        if level != SOL_SOCKET {
            return -ENOPROTOOPT;
        }
        let value = match name {
            SO_TYPE => SOCK_STREAM as u32,
            SO_ERROR => 0,
            SO_DOMAIN => u32::from(domain),
            SO_SNDBUF | SO_RCVBUF => BUFFER,
            _ => return -ENOPROTOOPT,
        };
        let Some(len) = self
            .mem
            .bytes(lenp, 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        else {
            return -errno::EFAULT;
        };
        if len < 4 {
            return -errno::EINVAL;
        }
        match self.mem.bytes_mut(out, 4) {
            Some(at) => at.copy_from_slice(&value.to_le_bytes()),
            None => return -errno::EFAULT,
        }
        match self.mem.bytes_mut(lenp, 4) {
            Some(at) => at.copy_from_slice(&4u32.to_le_bytes()),
            None => return -errno::EFAULT,
        }
        0
    }
}
