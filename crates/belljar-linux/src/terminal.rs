//! A terminal the caller gives as a standard stream (ADR hku3): its calls go to the host, which
//! answers them on the terminal of the host in Linux's form, and a signal the caller sends goes to
//! the world's foreground process group.

use core::sync::atomic::Ordering;

use crate::{Memory, Sentry, errno, link::op};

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

    fn put_i32(&mut self, at: u64, value: i32) -> i64 {
        match self.mem.bytes_mut(at, 4) {
            Some(out) => {
                out.copy_from_slice(&value.to_le_bytes());
                0
            }
            None => -errno::EFAULT,
        }
    }

    /// The running processes in group `group`, as a bit each.
    fn procs_in_group(&self, group: i64) -> u64 {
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
