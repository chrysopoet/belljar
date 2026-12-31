//! The program's standard streams as streams of the host that the caller gives (ADR hf8d): a pipe's
//! end, a socket or a terminal for descriptors 0 to 2, read and written while the program runs.

use std::fmt;
use std::sync::Arc;

/// A stream of the host that one standard stream of the program reads or writes. poet-vm reads
/// and writes a copy of its descriptor, which it makes non-blocking, and closes that copy when the
/// run ends; the caller's own descriptor is closed when the last [`Streams`] holding it goes.
pub struct Stream {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    #[cfg(windows)]
    handle: std::os::windows::io::OwnedHandle,
}

impl Stream {
    /// The host's descriptor of the stream.
    #[cfg(unix)]
    pub fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        use std::os::fd::AsFd;
        self.fd.as_fd()
    }

    /// The host's handle of the stream.
    #[cfg(windows)]
    pub fn as_handle(&self) -> std::os::windows::io::BorrowedHandle<'_> {
        use std::os::windows::io::AsHandle;
        self.handle.as_handle()
    }
}

#[cfg(unix)]
impl From<std::os::fd::OwnedFd> for Stream {
    fn from(fd: std::os::fd::OwnedFd) -> Stream {
        Stream { fd }
    }
}

#[cfg(unix)]
impl From<std::os::unix::net::UnixStream> for Stream {
    fn from(stream: std::os::unix::net::UnixStream) -> Stream {
        Stream { fd: stream.into() }
    }
}

impl From<std::fs::File> for Stream {
    fn from(file: std::fs::File) -> Stream {
        Stream {
            #[cfg(unix)]
            fd: file.into(),
            #[cfg(windows)]
            handle: file.into(),
        }
    }
}

/// The three standard streams the caller gives: the output and the error output, and the input
/// when it gives one. Clones share the streams.
#[derive(Clone)]
pub struct Streams {
    input: Option<Arc<Stream>>,
    output: Arc<Stream>,
    error: Arc<Stream>,
}

impl Streams {
    /// Descriptors 1 and 2 write `output` and `error`. Descriptor 0 reads the world's
    /// [`crate::World::input`] bytes, unless [`Streams::with_input`] gives a stream.
    pub fn new(output: impl Into<Stream>, error: impl Into<Stream>) -> Streams {
        Streams {
            input: None,
            output: Arc::new(output.into()),
            error: Arc::new(error.into()),
        }
    }

    /// The same streams, with descriptor 0 reading `input`.
    pub fn with_input(mut self, input: impl Into<Stream>) -> Streams {
        self.input = Some(Arc::new(input.into()));
        self
    }

    /// The stream of descriptor `n`, 0 to 2, if the caller gave one.
    pub fn of(&self, n: u8) -> Option<&Stream> {
        match n {
            0 => self.input.as_deref(),
            1 => Some(&self.output),
            2 => Some(&self.error),
            _ => None,
        }
    }
}

impl PartialEq for Streams {
    fn eq(&self, other: &Streams) -> bool {
        let same = |a: &Option<Arc<Stream>>, b: &Option<Arc<Stream>>| match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same(&self.input, &other.input)
            && Arc::ptr_eq(&self.output, &other.output)
            && Arc::ptr_eq(&self.error, &other.error)
    }
}

impl Eq for Streams {}

impl fmt::Debug for Streams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Streams")
            .field("input", &self.input.is_some())
            .finish_non_exhaustive()
    }
}
