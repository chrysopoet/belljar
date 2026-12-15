//! The boundary port: every crossing of a world goes to the caller's port, which decides it
//! (ADR nz4h). The core decides nothing itself; a world with no port reaches nothing outside it.

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;

/// `EACCES`: what a program gets for a crossing no port allowed (Linux's number).
pub const EACCES: i32 = 13;

/// A call that leaves the world, as data the caller decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Crossing {
    /// A stream connection to `address`, as the program's `connect` named it.
    Connect {
        /// Where the program connects.
        address: Address,
    },
}

/// An address a program connects to, as its `sockaddr` named it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    /// An IPv4 or IPv6 address and a port.
    Inet {
        /// The address.
        ip: IpAddr,
        /// The port.
        port: u16,
    },
    /// A Unix socket's path, as bytes.
    Unix {
        /// The path.
        path: Vec<u8>,
    },
}

/// A connected stream on the host that a world's connection is carried over, byte for byte. The
/// port makes it, connected; belljar only reads and writes it, and closes it with the program's
/// socket.
pub struct Link {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    #[cfg(windows)]
    socket: std::os::windows::io::OwnedSocket,
}

impl Link {
    /// The host's descriptor of the link.
    #[cfg(unix)]
    pub fn into_fd(self) -> std::os::fd::OwnedFd {
        self.fd
    }

    /// The host's socket of the link.
    #[cfg(windows)]
    pub fn into_socket(self) -> std::os::windows::io::OwnedSocket {
        self.socket
    }
}

#[cfg(unix)]
impl From<std::os::unix::net::UnixStream> for Link {
    fn from(stream: std::os::unix::net::UnixStream) -> Link {
        Link { fd: stream.into() }
    }
}

impl From<std::net::TcpStream> for Link {
    fn from(stream: std::net::TcpStream) -> Link {
        Link {
            #[cfg(unix)]
            fd: stream.into(),
            #[cfg(windows)]
            socket: stream.into(),
        }
    }
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Link")
    }
}

/// A caller's answer to a crossing.
#[derive(Debug)]
pub enum Decision {
    /// The connection goes ahead over this link.
    Link(Link),
    /// The crossing is refused: the program's call fails with `errno`. The world keeps running.
    Refuse {
        /// The error the program's call returns, positive, as Linux numbers it.
        errno: i32,
    },
}

/// The caller's port. The sentry asks it about each crossing, and nothing else decides one.
pub trait Boundary: Send + Sync {
    /// Decides `crossing`.
    fn decide(&self, crossing: &Crossing) -> Decision;
}

/// The default port: every crossing is refused with [`EACCES`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Closed;

impl Boundary for Closed {
    fn decide(&self, _crossing: &Crossing) -> Decision {
        Decision::Refuse { errno: EACCES }
    }
}

/// A world's port, as a value: cloned with the world, and equal when it is the same port.
#[derive(Clone)]
pub struct Port {
    inner: Arc<dyn Boundary>,
    open: bool,
}

impl Port {
    /// A port that decides with `boundary`.
    pub fn new(boundary: impl Boundary + 'static) -> Port {
        Port {
            inner: Arc::new(boundary),
            open: true,
        }
    }

    /// Decides `crossing` with this port.
    pub fn decide(&self, crossing: &Crossing) -> Decision {
        self.inner.decide(crossing)
    }

    /// Whether the world was given a port of its caller's. A world with the default port makes
    /// no socket to the outside at all, as it did before ports existed.
    pub fn is_open(&self) -> bool {
        self.open
    }
}

impl Default for Port {
    fn default() -> Port {
        Port {
            inner: Arc::new(Closed),
            open: false,
        }
    }
}

impl PartialEq for Port {
    fn eq(&self, other: &Port) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for Port {}

impl fmt::Debug for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.open {
            "Port(open)"
        } else {
            "Port(closed)"
        })
    }
}
