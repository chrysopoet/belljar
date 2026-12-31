//! The host side of a world's links (ADR nz4h): the streams the caller's boundary port gave, one
//! for each link the sentry made, read and written for the program, never waiting. A wait that
//! involves links sleeps in `poll` on the links and on a waker the crew pokes.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use poet_vm::boundary::{Address, Crossing, Decision, Port};
use poet_vm_linux::link::{LINKS, op};

use crate::crew::Poke;

/// What the host reads and writes of the program's memory, for a link call.
pub(crate) trait ProgramMemory {
    /// A copy of the program's `len` bytes at `addr`, if they are its memory.
    fn read(&self, addr: u64, len: u64) -> Option<Vec<u8>>;
    /// The host's places of the program's writable `len` bytes at `addr`, in order.
    fn places(&self, addr: u64, len: u64) -> Option<Vec<(*mut u8, usize)>>;
}

/// Writes `bytes` at the program's `addr`.
pub(crate) fn write_program(mem: &dyn ProgramMemory, addr: u64, bytes: &[u8]) -> Option<()> {
    let mut done = 0;
    for (at, n) in mem.places(addr, bytes.len() as u64)? {
        // SAFETY: `places` gave `n` writable bytes at `at`, the program's memory the stopped vCPU
        // named; nothing else holds a reference to them.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr().add(done), at, n) };
        done += n;
    }
    Some(())
}

/// Linux's errors, as a link answers them.
pub(crate) mod linux {
    pub const EBADF: i64 = 9;
    pub const EAGAIN: i64 = 11;
    pub const EFAULT: i64 = 14;
    pub const EINVAL: i64 = 22;
    pub const EACCES: i64 = 13;
    pub const EPIPE: i64 = 32;
    pub const EIO: i64 = 5;
    pub const ENOTCONN: i64 = 107;
    pub const EISCONN: i64 = 106;
    pub const ETIMEDOUT: i64 = 110;
    pub const EINTR: i64 = 4;
}

/// The Linux error of the host's error `code`, for the errors a stream gives.
fn linux_errno(code: i32) -> i64 {
    match code {
        35 => linux::EAGAIN,
        32 => linux::EPIPE,
        54 => 104, // ECONNRESET
        57 => linux::ENOTCONN,
        58 => 108, // ESHUTDOWN
        60 => linux::ETIMEDOUT,
        61 => 111, // ECONNREFUSED
        53 => 103, // ECONNABORTED
        51 => 101, // ENETUNREACH
        65 => 113, // EHOSTUNREACH
        55 => 105, // ENOBUFS
        9 => linux::EBADF,
        4 => linux::EINTR,
        22 => linux::EINVAL,
        14 => linux::EFAULT,
        25 => 25, // ENOTTY
        _ => linux::EIO,
    }
}

pub(crate) fn last_errno() -> i64 {
    -linux_errno(std::io::Error::last_os_error().raw_os_error().unwrap_or(5))
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

const POLLIN: i16 = 0x1;
const POLLOUT: i16 = 0x4;
const POLLERR: i16 = 0x8;
const POLLHUP: i16 = 0x10;
/// Linux's `POLLRDHUP`, which the host has not: the peer closed its writing side.
const LINUX_POLLRDHUP: u32 = 0x2000;
const MSG_PEEK: i32 = 0x2;
const F_GETFL: i32 = 3;
const F_SETFL: i32 = 4;
const O_NONBLOCK: i32 = 0x4;
const SOL_SOCKET: i32 = 0xffff;
const SO_NOSIGPIPE: i32 = 0x1022;
/// `F_SETNOSIGPIPE`: a write to a pipe with no reader gives `EPIPE` and raises no signal.
const F_SETNOSIGPIPE: i32 = 73;
const FIONREAD: u64 = 0x4004_667f;

unsafe extern "C" {
    fn poll(fds: *mut PollFd, nfds: u32, timeout: i32) -> i32;
    fn recv(fd: i32, buf: *mut u8, len: usize, flags: i32) -> isize;
    fn send(fd: i32, buf: *const u8, len: usize, flags: i32) -> isize;
    fn read(fd: i32, buf: *mut core::ffi::c_void, len: usize) -> isize;
    fn write(fd: i32, buf: *const core::ffi::c_void, len: usize) -> isize;
    fn shutdown(fd: i32, how: i32) -> i32;
    fn fcntl(fd: i32, cmd: i32, ...) -> i32;
    fn setsockopt(fd: i32, level: i32, name: i32, value: *const u8, len: u32) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn pipe(fds: *mut i32) -> i32;
}

/// Makes a write to `fd` whose reader is gone give `EPIPE` and raise no signal in the host.
fn no_signal(fd: RawFd, socket: bool) {
    let on: i32 = 1;
    // SAFETY: `fd` is open, a descriptor this module holds; `SO_NOSIGPIPE` takes an int, and
    // `F_SETNOSIGPIPE` an int argument.
    unsafe {
        if socket {
            setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, (&on as *const i32).cast(), 4);
        } else {
            fcntl(fd, F_SETNOSIGPIPE, 1);
        }
    }
}

fn set_nonblocking(fd: RawFd) {
    // SAFETY: `fd` is open, a descriptor this module holds.
    unsafe {
        let flags = fcntl(fd, F_GETFL);
        fcntl(fd, F_SETFL, flags | O_NONBLOCK);
    }
}

/// A link's host stream, the address the program connected to, and whether it is a socket or a
/// terminal: a standard stream the caller gave may be a pipe, a terminal or a file (ADR hf8d,
/// ADR hku3).
struct Stream {
    fd: OwnedFd,
    peer: Vec<u8>,
    socket: bool,
    terminal: bool,
}

/// What a stream of the host is, for a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamKind {
    /// A socket.
    Socket,
    /// A terminal (ADR hku3).
    Terminal,
    /// A pipe or a file, which answers as a pipe.
    Other,
}

unsafe extern "C" {
    fn isatty(fd: i32) -> i32;
}

/// What the stream at `fd` is; `None` for a kind no read or write reaches, a folder.
pub(crate) fn stream_kind(fd: std::os::fd::BorrowedFd<'_>) -> Option<StreamKind> {
    use std::os::unix::fs::FileTypeExt;
    let file = std::fs::File::from(fd.try_clone_to_owned().ok()?);
    let kind = file.metadata().ok()?.file_type();
    if kind.is_dir() {
        return None;
    }
    // SAFETY: a plain call on a descriptor this function holds.
    Some(if kind.is_socket() {
        StreamKind::Socket
    } else if unsafe { isatty(file.as_raw_fd()) } == 1 {
        StreamKind::Terminal
    } else {
        StreamKind::Other
    })
}

/// A thread's waker: a pipe whose read end a link wait polls, and whose write end the crew pokes.
pub(crate) struct Waker {
    read: std::fs::File,
    write: std::fs::File,
}

impl Waker {
    fn new() -> Option<Waker> {
        let mut fds = [0i32; 2];
        // SAFETY: `fds` holds two descriptors.
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: `pipe` made both, and nothing else owns them.
        let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        set_nonblocking(read.as_raw_fd());
        set_nonblocking(write.as_raw_fd());
        Some(Waker {
            read: read.into(),
            write: write.into(),
        })
    }

    /// Empties the pipe, so the next poll sleeps again.
    fn drain(&self) {
        use std::io::Read;
        let mut buf = [0u8; 64];
        while (&self.read).read(&mut buf).is_ok_and(|n| n > 0) {}
    }
}

impl Poke for Waker {
    fn poke(&self) {
        use std::io::Write;
        // A full pipe already wakes the wait, so a write that does not fit is not needed.
        let _ = (&self.write).write(&[1]);
    }
}

/// The links of one world.
pub(crate) struct Links {
    port: Port,
    streams: Mutex<Vec<Option<Stream>>>,
    wakers: Mutex<Vec<Option<Arc<Waker>>>>,
    deterministic: bool,
}

impl Links {
    /// The links of a world with `port`, and links 0 to 2 for the standard streams the caller gave
    /// (ADR hf8d), each a copy of the caller's descriptor, made non-blocking. A deterministic world
    /// connects nothing.
    pub(crate) fn new(
        port: Port,
        deterministic: bool,
        standard: Option<&poet_vm::Streams>,
    ) -> Result<Links, poet_vm::Error> {
        let mut streams: Vec<Option<Stream>> = (0..LINKS).map(|_| None).collect();
        for n in 0..3u8 {
            let Some(given) = standard.and_then(|s| s.of(n)) else {
                continue;
            };
            let unusable = || poet_vm::Error::StreamUnusable { stream: n };
            let kind = stream_kind(given.as_fd()).ok_or_else(unusable)?;
            let socket = kind == StreamKind::Socket;
            let fd = given.as_fd().try_clone_to_owned().map_err(|_| unusable())?;
            set_nonblocking(fd.as_raw_fd());
            no_signal(fd.as_raw_fd(), socket);
            streams[usize::from(n)] = Some(Stream {
                fd,
                peer: Vec::new(),
                socket,
                terminal: kind == StreamKind::Terminal,
            });
        }
        Ok(Links {
            port,
            streams: Mutex::new(streams),
            wakers: Mutex::new((0..poet_vm_linux::MAX_THREADS).map(|_| None).collect()),
            deterministic,
        })
    }

    fn with_fd<T>(&self, id: u64, f: impl FnOnce(RawFd, &[u8], bool) -> T) -> Result<T, i64> {
        let streams = self.streams.lock().expect("the links' lock");
        match streams.get(id as usize).and_then(Option::as_ref) {
            Some(s) => Ok(f(s.fd.as_raw_fd(), &s.peer, s.socket)),
            None => Err(-linux::ENOTCONN),
        }
    }

    /// Calls `f` with the descriptor of link `id`, under the links' lock, when it is a terminal;
    /// `ENOTTY` when it is not.
    fn with_terminal(&self, id: u64, f: impl FnOnce(RawFd) -> i64) -> Result<i64, i64> {
        let streams = self.streams.lock().expect("the links' lock");
        match streams.get(id as usize).and_then(Option::as_ref) {
            Some(s) if s.terminal => Ok(f(s.fd.as_raw_fd())),
            _ => Err(-25), // ENOTTY
        }
    }

    /// The waker of the thread in `slot`, made on its first wait.
    pub(crate) fn waker(&self, slot: u32) -> Option<Arc<Waker>> {
        let mut wakers = self.wakers.lock().expect("the wakers' lock");
        let entry = wakers.get_mut(slot as usize)?;
        if entry.is_none() {
            *entry = Waker::new().map(Arc::new);
        }
        entry.clone()
    }

    /// The descriptors of the links of `read` and `write`, a bit each, with what to wait for.
    pub(crate) fn watched(&self, read_mask: u64, write_mask: u64) -> Vec<(RawFd, i16)> {
        let streams = self.streams.lock().expect("the links' lock");
        let mut out = Vec::new();
        for id in 0..LINKS {
            let mut events = 0;
            if read_mask & (1 << id) != 0 {
                events |= POLLIN;
            }
            if write_mask & (1 << id) != 0 {
                events |= POLLOUT;
            }
            if events != 0
                && let Some(s) = &streams[id]
            {
                out.push((s.fd.as_raw_fd(), events));
            }
        }
        out
    }

    /// Answers link call `op` with `args`, for the program whose memory is `mem`. `WAIT` is not
    /// answered here: it needs the crew.
    pub(crate) fn call(&self, call: u64, args: [u64; 5], mem: &dyn ProgramMemory) -> i64 {
        let id = args[0];
        if call != op::WAIT && id >= LINKS as u64 {
            return -linux::EBADF;
        }
        let answer = match call {
            op::CONNECT => self.connect(id, args[1], args[2], mem),
            op::RECV => self.with_fd(id, |fd, _, socket| {
                recv_into(fd, args[1], args[2], args[3], socket, mem)
            }),
            op::SEND => self.with_fd(id, |fd, _, socket| match mem.read(args[1], args[2]) {
                Some(bytes) => send_all(fd, &bytes, socket),
                None => -linux::EFAULT,
            }),
            op::WRITEV => self.with_fd(id, |fd, _, socket| match gather(args[1], args[2], mem) {
                Some(bytes) => send_all(fd, &bytes, socket),
                None => -linux::EFAULT,
            }),
            op::SHUTDOWN => self.with_fd(id, |fd, _, _| {
                // SAFETY: `fd` is a stream this module holds.
                match unsafe { shutdown(fd, args[1] as i32) } {
                    0 => 0,
                    _ => last_errno(),
                }
            }),
            op::CLOSE => {
                self.streams.lock().expect("the links' lock")[id as usize] = None;
                Ok(0)
            }
            op::READY => self.with_fd(id, |fd, _, _| ready(fd, args[1] as u32)),
            op::WAITING => self.with_fd(id, |fd, _, _| {
                let mut n: i32 = 0;
                // SAFETY: `FIONREAD` writes an int at `n`.
                match unsafe { ioctl(fd, FIONREAD, &mut n as *mut i32) } {
                    0 => i64::from(n),
                    _ => last_errno(),
                }
            }),
            op::PEERNAME => self.with_fd(id, |_, peer, _| write_name(peer, args[1], args[2], mem)),
            op::SOCKNAME => Ok(write_name(&own_name(args[3]), args[1], args[2], mem)),
            op::TERMIOS => {
                self.with_terminal(id, |fd| crate::termios::termios(fd, args[1], args[2], mem))
            }
            op::WINSIZE => {
                self.with_terminal(id, |fd| crate::termios::winsize(fd, args[1], args[2], mem))
            }
            _ => Ok(-linux::EINVAL),
        };
        answer.unwrap_or_else(|e| e)
    }

    fn connect(&self, id: u64, addr: u64, len: u64, mem: &dyn ProgramMemory) -> Result<i64, i64> {
        if self.deterministic {
            return Ok(-linux::EACCES);
        }
        if self.streams.lock().expect("the links' lock")[id as usize].is_some() {
            return Ok(-linux::EISCONN);
        }
        let Some(bytes) = mem.read(addr, len) else {
            return Ok(-linux::EFAULT);
        };
        let Some(address) = parse_address(&bytes) else {
            return Ok(-linux::EINVAL);
        };
        match self.port.decide(&Crossing::Connect { address }) {
            Decision::Refuse { errno } => Ok(-i64::from(errno.max(1))),
            Decision::Link(link) => {
                let fd = link.into_fd();
                set_nonblocking(fd.as_raw_fd());
                no_signal(fd.as_raw_fd(), true);
                self.streams.lock().expect("the links' lock")[id as usize] = Some(Stream {
                    fd,
                    peer: bytes,
                    socket: true,
                    terminal: false,
                });
                Ok(0)
            }
        }
    }

    /// Sleeps until a descriptor of `watched` is ready, the waker is poked, or `left` passes;
    /// gives whether a descriptor is ready.
    pub(crate) fn sleep(watched: &[(RawFd, i16)], waker: &Waker, left: Option<Duration>) -> bool {
        let mut fds: Vec<PollFd> = watched
            .iter()
            .map(|&(fd, events)| PollFd {
                fd,
                events,
                revents: 0,
            })
            .collect();
        fds.push(PollFd {
            fd: waker.read.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        });
        // A long wait looks again each second, so nothing is lost if a poke is.
        let ms = left.map_or(1000, |d| d.as_millis().clamp(0, 1000) as i32);
        // SAFETY: `fds` holds `fds.len()` entries.
        let n = unsafe { poll(fds.as_mut_ptr(), fds.len() as u32, ms) };
        waker.drain();
        n > 0
            && fds[..fds.len() - 1]
                .iter()
                .any(|p| p.revents & (POLLIN | POLLOUT | POLLERR | POLLHUP) != 0)
    }
}

/// The address of a Linux `sockaddr`.
fn parse_address(b: &[u8]) -> Option<Address> {
    let family = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
    match family {
        2 if b.len() >= 8 => Some(Address::Inet {
            ip: IpAddr::V4(Ipv4Addr::new(b[4], b[5], b[6], b[7])),
            port: u16::from_be_bytes([b[2], b[3]]),
        }),
        10 if b.len() >= 24 => {
            let mut ip = [0u8; 16];
            ip.copy_from_slice(&b[8..24]);
            Some(Address::Inet {
                ip: IpAddr::V6(Ipv6Addr::from(ip)),
                port: u16::from_be_bytes([b[2], b[3]]),
            })
        }
        1 => {
            let path = &b[2..];
            let end = match path.first() {
                // An abstract name keeps its bytes; a path ends at its first zero.
                Some(0) => path.len(),
                _ => path.iter().position(|&c| c == 0).unwrap_or(path.len()),
            };
            Some(Address::Unix {
                path: path[..end].to_vec(),
            })
        }
        _ => None,
    }
}

/// A link's own address: a loopback one of its family, with no port.
fn own_name(domain: u64) -> Vec<u8> {
    match domain {
        2 => {
            let mut b = vec![0u8; 16];
            b[..2].copy_from_slice(&2u16.to_le_bytes());
            b[4..8].copy_from_slice(&[127, 0, 0, 1]);
            b
        }
        10 => {
            let mut b = vec![0u8; 28];
            b[..2].copy_from_slice(&10u16.to_le_bytes());
            b[23] = 1;
            b
        }
        _ => 1u16.to_le_bytes().to_vec(),
    }
}

/// Writes `name` at the program's `out`, cut to the length at `lenp`, and its whole length there.
fn write_name(name: &[u8], out: u64, lenp: u64, mem: &dyn ProgramMemory) -> i64 {
    let Some(len) = mem.read(lenp, 4) else {
        return -linux::EFAULT;
    };
    let room = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
    let n = room.min(name.len());
    if n > 0 && write_program(mem, out, &name[..n]).is_none() {
        return -linux::EFAULT;
    }
    match write_program(mem, lenp, &(name.len() as u32).to_le_bytes()) {
        Some(()) => 0,
        None => -linux::EFAULT,
    }
}

/// Reads what the stream has, at most `len`, into the program's `buf`, never waiting.
fn recv_into(
    fd: RawFd,
    buf: u64,
    len: u64,
    flags: u64,
    socket: bool,
    mem: &dyn ProgramMemory,
) -> i64 {
    let len = len.min(1 << 20);
    if len == 0 {
        return 0;
    }
    let Some(places) = mem.places(buf, len) else {
        return -linux::EFAULT;
    };
    let host_flags = if flags & 0x2 != 0 { MSG_PEEK } else { 0 };
    let mut total = 0i64;
    for (at, n) in places {
        // SAFETY: `places` gave `n` writable bytes at `at`.
        let got = unsafe {
            match socket {
                true => recv(fd, at, n, host_flags),
                false => read(fd, at.cast(), n),
            }
        };
        if got < 0 {
            return if total > 0 { total } else { last_errno() };
        }
        total += got as i64;
        if (got as usize) < n || host_flags != 0 {
            break;
        }
    }
    total
}

/// Writes what the stream takes of `bytes`, never waiting.
fn send_all(fd: RawFd, bytes: &[u8], socket: bool) -> i64 {
    if bytes.is_empty() {
        return 0;
    }
    // SAFETY: `bytes` is a live slice.
    let sent = unsafe {
        match socket {
            true => send(fd, bytes.as_ptr(), bytes.len(), 0),
            false => write(fd, bytes.as_ptr().cast(), bytes.len()),
        }
    };
    if sent < 0 { last_errno() } else { sent as i64 }
}

/// The bytes of the program's `iovec` table at `iov`, `count` long, at most 1 MiB of them.
pub(crate) fn gather(iov: u64, count: u64, mem: &dyn ProgramMemory) -> Option<Vec<u8>> {
    if count > 1024 {
        return None;
    }
    let table = mem.read(iov, count * 16)?;
    let mut out = Vec::new();
    for entry in table.as_chunks::<16>().0 {
        let base = u64::from_le_bytes(entry[..8].try_into().ok()?);
        let len = u64::from_le_bytes(entry[8..].try_into().ok()?);
        let take = len.min((1 << 20) - out.len() as u64);
        if take > 0 {
            out.extend(mem.read(base, take)?);
        }
        if out.len() >= 1 << 20 {
            break;
        }
    }
    Some(out)
}

/// What the stream is ready for now, of `asked`, in Linux's `poll` bits.
fn ready(fd: RawFd, asked: u32) -> i64 {
    let mut p = PollFd {
        fd,
        events: (asked as i16) & (POLLIN | POLLOUT),
        revents: 0,
    };
    // SAFETY: one entry.
    if unsafe { poll(&mut p, 1, 0) } < 0 {
        return last_errno();
    }
    let mut out = (p.revents & (POLLIN | POLLOUT | POLLERR | POLLHUP)) as u32;
    if asked & LINUX_POLLRDHUP != 0 && p.revents & POLLIN != 0 {
        let mut b = 0u8;
        // SAFETY: a one-byte peek into `b`.
        if unsafe { recv(fd, &mut b, 1, MSG_PEEK) } == 0 {
            out |= LINUX_POLLRDHUP;
        }
    }
    i64::from(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inet_address_reads_its_ip_and_port() {
        let mut b = vec![0u8; 16];
        b[..2].copy_from_slice(&2u16.to_le_bytes());
        b[2..4].copy_from_slice(&8080u16.to_be_bytes());
        b[4..8].copy_from_slice(&[127, 0, 0, 1]);
        assert_eq!(
            parse_address(&b),
            Some(Address::Inet {
                ip: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 8080
            })
        );
    }

    #[test]
    fn a_unix_path_ends_at_its_first_zero_and_an_abstract_name_keeps_its_bytes() {
        let mut b = 1u16.to_le_bytes().to_vec();
        b.extend_from_slice(b"/run/s.sock\0junk");
        assert_eq!(
            parse_address(&b),
            Some(Address::Unix {
                path: b"/run/s.sock".to_vec()
            })
        );
        let mut a = 1u16.to_le_bytes().to_vec();
        a.extend_from_slice(b"\0name");
        assert_eq!(
            parse_address(&a),
            Some(Address::Unix {
                path: b"\0name".to_vec()
            })
        );
    }

    #[test]
    fn an_unknown_family_or_a_short_address_is_none() {
        assert_eq!(parse_address(&[9, 0, 0, 0]), None);
        assert_eq!(parse_address(&[2, 0, 0]), None);
    }

    #[test]
    fn host_errors_become_linux_errors() {
        assert_eq!(linux_errno(35), 11);
        assert_eq!(linux_errno(61), 111);
        assert_eq!(linux_errno(999), 5);
    }
}
