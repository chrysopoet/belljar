//! The boundary port: every crossing of a world goes to the caller's port, which decides it
//! (ADR nz4h). The core decides nothing itself; the default port refuses every crossing.

use std::fmt;
use std::sync::Arc;

/// `EACCES`: what a world with no port gets for a crossing, as it gets for any socket it may not
/// make (Linux's number).
pub const EACCES: i32 = 13;

/// A call that leaves the world, as data the caller decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Crossing {
    /// A socket of a family the world does not hold inside itself (not a pair of its own), as
    /// `socket(domain, kind, protocol)` gives it. The connection a port then allows is a later
    /// part of this port (ADR nz4h).
    Socket {
        /// The address family, as the program gave it.
        domain: u64,
        /// The socket type and its flags, as the program gave them.
        kind: u64,
        /// The protocol, as the program gave it.
        protocol: u64,
    },
}

/// A caller's answer to a crossing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The crossing may go ahead. The connection itself comes with a later part of the port.
    Allow,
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
}

impl Port {
    /// A port that decides with `boundary`.
    pub fn new(boundary: impl Boundary + 'static) -> Port {
        Port {
            inner: Arc::new(boundary),
        }
    }

    /// Decides `crossing` with this port.
    pub fn decide(&self, crossing: &Crossing) -> Decision {
        self.inner.decide(crossing)
    }
}

impl Default for Port {
    fn default() -> Port {
        Port::new(Closed)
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
        f.write_str("Port")
    }
}
