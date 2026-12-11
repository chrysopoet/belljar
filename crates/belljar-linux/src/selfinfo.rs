//! What a process may ask about itself (ADR 0043): the path of its program, which
//! `/proc/self/exe` gives, and its resource use.

use crate::{Memory, Sentry, errno};

/// The most bytes of a program's path kept; a longer one is not kept.
pub(crate) const EXE_MAX: usize = 255;
/// The only path of `/proc` a world answers, and its end.
const SELF_EXE: &[u8] = b"/proc/self/exe\0";
/// `struct rusage` on aarch64.
const RUSAGE_SIZE: usize = 144;
/// `getrusage`'s `who`: the process, its waited-for children, the calling thread.
const RUSAGE_SELF: u64 = 0;
const RUSAGE_CHILDREN: u64 = -1i64 as u64;
const RUSAGE_THREAD: u64 = 1;

/// The path of the program a process runs, from the root.
#[derive(Clone, Copy)]
pub(crate) struct ExePath {
    len: u8,
    bytes: [u8; EXE_MAX],
}

impl ExePath {
    /// No path: the first program of a world, which the host loaded, and one whose path is too
    /// long.
    pub(crate) const NONE: ExePath = ExePath {
        len: 0,
        bytes: [0; EXE_MAX],
    };

    /// The path `path`, as the layer or the image gives it: names from the root, no leading `/`.
    pub(crate) fn of(path: &[u8]) -> ExePath {
        if path.is_empty() || path.len() > EXE_MAX {
            return ExePath::NONE;
        }
        let mut bytes = [0; EXE_MAX];
        bytes[..path.len()].copy_from_slice(path);
        ExePath {
            len: path.len() as u8,
            bytes,
        }
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// `readlinkat` of `/proc/self/exe`: the program's absolute path, cut to `size` bytes and with
    /// no end, as `readlink` gives it. `None` for any other path, which the file calls answer.
    pub(crate) fn readlink_exe(&mut self, path: u64, buf: u64, size: u64) -> Option<i64> {
        if self.mem.bytes(path, SELF_EXE.len())? != SELF_EXE {
            return None;
        }
        if (size as i64) <= 0 {
            return Some(-errno::EINVAL);
        }
        let exe = self.exe;
        if exe.len == 0 {
            return Some(-errno::ENOENT);
        }
        // A path is `/` and its names.
        let mut full = [0u8; EXE_MAX + 1];
        full[0] = b'/';
        full[1..=usize::from(exe.len)].copy_from_slice(&exe.bytes[..usize::from(exe.len)]);
        let n = (usize::from(exe.len) + 1).min(usize::try_from(size).unwrap_or(usize::MAX));
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return Some(-errno::EFAULT);
        };
        out.copy_from_slice(&full[..n]);
        Some(n as i64)
    }

    /// `getrusage`: nothing is measured, so every counter is zero, as `wait4` gives (ADR 0034).
    pub(crate) fn getrusage(&mut self, who: u64, usage: u64) -> i64 {
        if !matches!(who, RUSAGE_SELF | RUSAGE_CHILDREN | RUSAGE_THREAD) {
            return -errno::EINVAL;
        }
        match self.mem.bytes_mut(usage, RUSAGE_SIZE) {
            Some(out) => {
                out.fill(0);
                0
            }
            None => -errno::EFAULT,
        }
    }
}
