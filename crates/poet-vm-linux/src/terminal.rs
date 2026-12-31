//! A terminal the caller gives as a standard stream (ADR hku3): its calls go to the host, which
//! answers them on the terminal of the host in Linux's form, and a signal the caller sends goes to
//! the world's foreground process group.

use core::sync::atomic::Ordering;

use crate::{Memory, STAT_SIZE, Sentry, Slot, errno, link::op, put_u32, put_u64};

/// The terminal's `ioctl` requests.
const TCGETS: u64 = 0x5401;
const TCSETS: u64 = 0x5402;
const TCSETSW: u64 = 0x5403;
const TCSETSF: u64 = 0x5404;
const TCSBRK: u64 = 0x5409;
const TCXONC: u64 = 0x540a;
const TCFLSH: u64 = 0x540b;
const TIOCSCTTY: u64 = 0x540e;
const TIOCGPGRP: u64 = 0x540f;
const TIOCSPGRP: u64 = 0x5410;
const TIOCGWINSZ: u64 = 0x5413;
const TIOCSWINSZ: u64 = 0x5414;
const TIOCNOTTY: u64 = 0x5422;
const TIOCGSID: u64 = 0x5429;
/// The `termios2` requests, which carry the speeds after Linux's `struct termios`: a C library may
/// use them in place of the four above (glibc does since 2.42).
const TCGETS2: u64 = 0x802c_542a;
const TCSETS2: u64 = 0x402c_542b;
const TCSETSW2: u64 = 0x402c_542c;
const TCSETSF2: u64 = 0x402c_542d;
/// Where `termios2`'s speeds lie, and the speed a terminal reads as.
const SPEEDS_AT: u64 = 36;
const SPEED: u32 = 38_400;
/// `SI_KERNEL`, the code of a signal a terminal sends.
const SI_KERNEL: i32 = 0x80;
/// The name a terminal the caller gives has in the world, which `ttyname` finds through
/// `/proc/self/fd`: the first pseudo-terminal, whichever of the host's it is.
pub(crate) const PTS_PATH: &[u8] = b"/dev/pts/0";
/// The controlling terminal's own name, which opens the terminal of the process.
const TTY_PATH: &[u8] = b"/dev/tty";
/// The folder `/proc/self/fd/`, whose entry for a terminal's descriptor links to [`PTS_PATH`].
const SELF_FD: &[u8] = b"/proc/self/fd/";
/// What `stat` gives for the terminal, through its descriptor or its name, as Linux's `devpts`
/// does for `/dev/pts/0`: the file system's device, inode 3 (`N + 3`), a character device only
/// its owner reads and writes and its group writes, and device 136:0.
const PTS_DEV: u64 = 0x18;
const PTS_INO: u64 = 3;
const PTS_MODE: u32 = 0o020000 | 0o620;
const PTS_RDEV: u64 = 136 << 8;

/// The terminal calls of [`op::TERMIOS`]: read, set now, set once the output is written, set once
/// it is written and the input dropped, and drop a queue.
pub mod termios_op {
    /// `[id, buf, GET]`: writes Linux's `struct termios` (36 bytes) at `buf`.
    pub const GET: u64 = 0;
    /// `[id, buf, SET]`: sets the terminal from Linux's `struct termios` at `buf`, now.
    pub const SET: u64 = 1;
    /// As [`SET`], once the output is written.
    pub const SET_DRAINED: u64 = 2;
    /// As [`SET`], once the output is written and the input waiting is dropped.
    pub const SET_FLUSHED: u64 = 3;
    /// `[id, queue, FLUSH]`: drops the input (0), the output (1) or both (2).
    pub const FLUSH: u64 = 4;
}
/// The window size calls of [`op::WINSIZE`].
pub mod winsize_op {
    /// `[id, buf, GET]`: writes `struct winsize` (8 bytes) at `buf`.
    pub const GET: u64 = 0;
    /// `[id, buf, SET]`: sets the window size from `struct winsize` at `buf`.
    pub const SET: u64 = 1;
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// An `ioctl` on a terminal link `id`: the terminal's own requests; `None` for one the ordinary
    /// paths answer.
    pub(crate) fn terminal_ioctl(&mut self, id: u8, request: u64, arg: u64) -> Option<i64> {
        let id = u64::from(id);
        let host = |s: &Self, call, args: [u64; 5]| s.mem.host_link(call, args);
        Some(match request {
            TCGETS => host(self, op::TERMIOS, [id, arg, termios_op::GET, 0, 0]),
            TCSETS | TCSETS2 => host(self, op::TERMIOS, [id, arg, termios_op::SET, 0, 0]),
            TCSETSW | TCSETSW2 => host(self, op::TERMIOS, [id, arg, termios_op::SET_DRAINED, 0, 0]),
            TCSETSF | TCSETSF2 => host(self, op::TERMIOS, [id, arg, termios_op::SET_FLUSHED, 0, 0]),
            // `struct termios`, then the input and output speeds.
            TCGETS2 => match host(self, op::TERMIOS, [id, arg, termios_op::GET, 0, 0]) {
                0 => match self.mem.bytes_mut(arg + SPEEDS_AT, 8) {
                    Some(out) => {
                        out[..4].copy_from_slice(&SPEED.to_le_bytes());
                        out[4..].copy_from_slice(&SPEED.to_le_bytes());
                        0
                    }
                    None => -errno::EFAULT,
                },
                err => err,
            },
            TCFLSH if arg <= 2 => host(self, op::TERMIOS, [id, arg, termios_op::FLUSH, 0, 0]),
            TCFLSH => -errno::EINVAL,
            TIOCGWINSZ => host(self, op::WINSIZE, [id, arg, winsize_op::GET, 0, 0]),
            TIOCSWINSZ => host(self, op::WINSIZE, [id, arg, winsize_op::SET, 0, 0]),
            // A world's writes reach the host's terminal as they are made, so there is nothing to
            // wait for or to pause; it is the controlling terminal of the world's one session.
            TCSBRK | TCXONC | TIOCSCTTY | TIOCNOTTY => 0,
            TIOCGPGRP => self.put_i32(arg, self.foreground as i32),
            TIOCGSID => self.put_i32(arg, crate::process::PID as i32),
            TIOCSPGRP => match self.mem.bytes(arg, 4) {
                None => -errno::EFAULT,
                Some(b) => {
                    let group = i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                    if group <= 0 {
                        -errno::EINVAL
                    } else if self.procs_in_group(group) == 0 {
                        -errno::EPERM
                    } else {
                        self.foreground = group;
                        0
                    }
                }
            },
            _ => return None,
        })
    }

    /// Writes `struct stat` of the terminal at `buf`: the same through its descriptor and its
    /// name, so `ttyname` finds the name is the descriptor's.
    pub(crate) fn write_terminal_stat(&mut self, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, PTS_DEV); // st_dev
        put_u64(out, 8, PTS_INO); // st_ino
        put_u32(out, 16, PTS_MODE); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 32, PTS_RDEV); // st_rdev
        put_u32(out, 56, 1024); // st_blksize
        0
    }

    /// The running process's lowest descriptor that is a terminal link, if it has one.
    fn terminal_fd(&self) -> Option<u64> {
        (0..crate::FDS as u64).find(|&fd| self.is_terminal(fd))
    }

    /// Whether descriptor `fd` of the running process is a terminal link.
    fn is_terminal(&self, fd: u64) -> bool {
        self.desc_index(fd)
            .and_then(|d| self.desc_at(d))
            .is_some_and(|desc| {
                matches!(desc.slot, Slot::Link { domain, .. } if domain == crate::link::TERMINAL)
            })
    }

    /// `readlinkat` of `/proc/self/fd/N` for a descriptor `N` that is a terminal: the terminal's
    /// name, cut to `size` bytes and with no end. `None` for any other path or descriptor, which
    /// the other calls answer.
    pub(crate) fn readlink_terminal_fd(&mut self, path: u64, buf: u64, size: u64) -> Option<i64> {
        if self.mem.bytes(path, SELF_FD.len())? != SELF_FD {
            return None;
        }
        let name = self.path(path).ok()?;
        let digits = &name[SELF_FD.len()..];
        if digits.is_empty() || digits.len() > 4 || !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let fd = digits
            .iter()
            .fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
        if !self.is_terminal(fd) {
            return None;
        }
        if (size as i64) <= 0 {
            return Some(-errno::EINVAL);
        }
        let n = PTS_PATH
            .len()
            .min(usize::try_from(size).unwrap_or(usize::MAX));
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return Some(-errno::EFAULT);
        };
        out.copy_from_slice(&PTS_PATH[..n]);
        Some(n as i64)
    }

    /// A call that names the terminal by its path, `/dev/pts/0` or `/dev/tty`, answered while
    /// the running process has the terminal open: `stat` gives what its descriptor gives, an
    /// access check passes for reading and writing, and an open names the terminal's description
    /// again, as `dup` does. `None` when the path is another or the process has no terminal, so
    /// the other calls answer (and a name the image lacks is `ENOENT`).
    pub(crate) fn terminal_by_name(&mut self, nr: u64, a: [u64; 6]) -> Option<i64> {
        use crate::{flags, nr};
        let named = |s: &Self, at: u64| {
            let path = s.path(at).ok()?;
            (path == PTS_PATH || path == TTY_PATH).then_some(())
        };
        match nr {
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH == 0 => {
                named(self, a[1])?;
                self.terminal_fd()?;
                Some(self.write_terminal_stat(a[2]))
            }
            nr::FACCESSAT | nr::FACCESSAT2 => {
                named(self, a[1])?;
                self.terminal_fd()?;
                Some(if a[2] & 1 != 0 { -errno::EACCES } else { 0 })
            }
            nr::OPENAT => {
                named(self, a[1])?;
                let fd = self.terminal_fd()?;
                if a[2] & flags::DIRECTORY != 0 {
                    return Some(-errno::ENOTDIR);
                }
                Some(self.dupfd(fd, 0, a[2] & crate::fd::O_CLOEXEC != 0))
            }
            _ => None,
        }
    }

    pub(crate) fn put_i32(&mut self, at: u64, value: i32) -> i64 {
        match self.mem.bytes_mut(at, 4) {
            Some(out) => {
                out.copy_from_slice(&value.to_le_bytes());
                0
            }
            None => -errno::EFAULT,
        }
    }

    /// The running processes in group `group`, as a bit each.
    pub(crate) fn procs_in_group(&self, group: i64) -> u64 {
        let mut found = 0;
        for (p, proc) in self.procs.procs.iter().enumerate() {
            if proc.state == crate::proc::State::Running && proc.pgid == group {
                found |= 1 << p;
            }
        }
        found
    }

    /// Takes the signals the caller sent from outside the world ([`Sentry::with_outside_word`])
    /// and sends each to every process of the foreground group, as a terminal sends `SIGINT` on
    /// its interrupt key. Costs one load when none was sent.
    #[inline]
    pub fn take_outside(&mut self) {
        let Some(word) = self.outside_word else {
            return;
        };
        if word.load(Ordering::Acquire) == 0 {
            return;
        }
        let sent = word.swap(0, Ordering::AcqRel);
        let group = self.procs_in_group(self.foreground);
        for sig in 1..64u64 {
            if sent & (1 << sig) == 0 {
                continue;
            }
            for p in 0..crate::proc::MAX_PROCS {
                if group & (1 << p) != 0 {
                    self.post(p, sig, SI_KERNEL);
                }
            }
        }
    }
}
