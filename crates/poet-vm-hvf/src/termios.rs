//! A terminal of the host, answered in Linux's form (ADR hku3): Linux's `struct termios` read from
//! and written to Darwin's, flag by flag and control character by control character, and the
//! window size, which both lay out alike.

use std::os::fd::RawFd;

use poet_vm_linux::terminal::{termios_op, winsize_op};

use crate::links::{ProgramMemory, last_errno, write_program};

/// Linux's `struct termios` as `TCGETS` writes it: four 32-bit flag words, the line discipline,
/// and 19 control characters.
pub(crate) const LINUX_TERMIOS: usize = 36;
const LINUX_NCCS: usize = 19;
/// Darwin's `NCCS`.
const DARWIN_NCCS: usize = 20;

/// Darwin's `struct termios`: four `unsigned long` flag words, 20 control characters, and the two
/// speeds.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Darwin {
    iflag: u64,
    oflag: u64,
    cflag: u64,
    lflag: u64,
    cc: [u8; DARWIN_NCCS],
    ispeed: u64,
    ospeed: u64,
}

/// Linux's terminal settings, its fields as `TCGETS` gives them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Linux {
    pub(crate) iflag: u32,
    pub(crate) oflag: u32,
    pub(crate) cflag: u32,
    pub(crate) lflag: u32,
    pub(crate) cc: [u8; LINUX_NCCS],
}

/// Each flag both systems have: Linux's bit, then Darwin's.
const IFLAG: &[(u32, u64)] = &[
    (0o1, 0x1),        // IGNBRK
    (0o2, 0x2),        // BRKINT
    (0o4, 0x4),        // IGNPAR
    (0o10, 0x8),       // PARMRK
    (0o20, 0x10),      // INPCK
    (0o40, 0x20),      // ISTRIP
    (0o100, 0x40),     // INLCR
    (0o200, 0x80),     // IGNCR
    (0o400, 0x100),    // ICRNL
    (0o2000, 0x200),   // IXON
    (0o4000, 0x800),   // IXANY
    (0o10000, 0x400),  // IXOFF
    (0o20000, 0x2000), // IMAXBEL
    (0o40000, 0x4000), // IUTF8
];
const OFLAG: &[(u32, u64)] = &[
    (0o1, 0x1),       // OPOST
    (0o4, 0x2),       // ONLCR
    (0o10, 0x10),     // OCRNL
    (0o20, 0x20),     // ONOCR
    (0o40, 0x40),     // ONLRET
    (0o100, 0x80),    // OFILL
    (0o200, 0x20000), // OFDEL
];
const CFLAG: &[(u32, u64)] = &[
    (0o20, 0x100),          // CSIZE's low bit
    (0o40, 0x200),          // CSIZE's high bit
    (0o100, 0x400),         // CSTOPB
    (0o200, 0x800),         // CREAD
    (0o400, 0x1000),        // PARENB
    (0o1000, 0x2000),       // PARODD
    (0o2000, 0x4000),       // HUPCL
    (0o4000, 0x8000),       // CLOCAL
    (0x8000_0000, 0x30000), // CRTSCTS
];
const LFLAG: &[(u32, u64)] = &[
    (0o1, 0x80),            // ISIG
    (0o2, 0x100),           // ICANON
    (0o10, 0x8),            // ECHO
    (0o20, 0x2),            // ECHOE
    (0o40, 0x4),            // ECHOK
    (0o100, 0x10),          // ECHONL
    (0o200, 0x8000_0000),   // NOFLSH
    (0o400, 0x40_0000),     // TOSTOP
    (0o1000, 0x40),         // ECHOCTL
    (0o2000, 0x20),         // ECHOPRT
    (0o4000, 0x1),          // ECHOKE
    (0o10000, 0x80_0000),   // FLUSHO
    (0o40000, 0x2000_0000), // PENDIN
    (0o100000, 0x400),      // IEXTEN
];
/// Each control character both systems have: Linux's index, then Darwin's.
const CC: &[(usize, usize)] = &[
    (0, 8),   // VINTR
    (1, 9),   // VQUIT
    (2, 3),   // VERASE
    (3, 5),   // VKILL
    (4, 0),   // VEOF
    (5, 17),  // VTIME
    (6, 16),  // VMIN
    (8, 12),  // VSTART
    (9, 13),  // VSTOP
    (10, 10), // VSUSP
    (11, 1),  // VEOL
    (12, 6),  // VREPRINT
    (13, 15), // VDISCARD
    (14, 4),  // VWERASE
    (15, 14), // VLNEXT
    (16, 2),  // VEOL2
];
/// Linux's speed bits of `c_cflag`, and the speed a terminal of the host reads as: `B38400`.
const CBAUD: u32 = 0o10017;
const B38400: u32 = 0o17;

fn to_linux(table: &[(u32, u64)], darwin: u64) -> u32 {
    table
        .iter()
        .filter(|(_, d)| darwin & d == *d)
        .fold(0, |acc, (l, _)| acc | l)
}

/// Darwin's word with each bit the table knows set from Linux's, and every other bit kept.
fn to_darwin(table: &[(u32, u64)], linux: u32, darwin: u64) -> u64 {
    let known = table.iter().fold(0, |acc, (_, d)| acc | d);
    table
        .iter()
        .filter(|(l, _)| linux & l != 0)
        .fold(darwin & !known, |acc, (_, d)| acc | d)
}

impl Linux {
    /// The settings of a terminal of the host, as Linux gives them.
    pub(crate) fn of(d: &Darwin) -> Linux {
        let mut cc = [0u8; LINUX_NCCS];
        for (l, dc) in CC {
            cc[*l] = d.cc[*dc];
        }
        Linux {
            iflag: to_linux(IFLAG, d.iflag),
            oflag: to_linux(OFLAG, d.oflag),
            cflag: to_linux(CFLAG, d.cflag) | B38400,
            lflag: to_linux(LFLAG, d.lflag),
            cc,
        }
    }

    /// Darwin's settings `now` with every field Linux has set from these; the speeds and the
    /// bits Linux does not have are kept.
    pub(crate) fn onto(&self, now: &Darwin) -> Darwin {
        let mut d = *now;
        d.iflag = to_darwin(IFLAG, self.iflag, now.iflag);
        d.oflag = to_darwin(OFLAG, self.oflag, now.oflag);
        d.cflag = to_darwin(CFLAG, self.cflag & !CBAUD, now.cflag);
        d.lflag = to_darwin(LFLAG, self.lflag, now.lflag);
        for (l, dc) in CC {
            d.cc[*dc] = self.cc[*l];
        }
        d
    }

    /// The 36 bytes of `TCGETS`.
    pub(crate) fn bytes(&self) -> [u8; LINUX_TERMIOS] {
        let mut out = [0u8; LINUX_TERMIOS];
        for (i, word) in [self.iflag, self.oflag, self.cflag, self.lflag]
            .iter()
            .enumerate()
        {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_le_bytes());
        }
        // `c_line` at 16 stays 0, the line discipline every terminal has.
        out[17..].copy_from_slice(&self.cc);
        out
    }

    /// Reads the 36 bytes of `TCSETS`.
    pub(crate) fn read(b: &[u8]) -> Linux {
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let mut cc = [0u8; LINUX_NCCS];
        cc.copy_from_slice(&b[17..LINUX_TERMIOS]);
        Linux {
            iflag: word(0),
            oflag: word(4),
            cflag: word(8),
            lflag: word(12),
            cc,
        }
    }
}

unsafe extern "C" {
    fn tcgetattr(fd: i32, t: *mut Darwin) -> i32;
    fn tcsetattr(fd: i32, when: i32, t: *const Darwin) -> i32;
    fn tcflush(fd: i32, queue: i32) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

/// Darwin's `TIOCGWINSZ` and `TIOCSWINSZ`.
const TIOCGWINSZ: u64 = 0x4008_7468;
const TIOCSWINSZ: u64 = 0x8008_7467;
const WINSIZE: usize = 8;

fn get(fd: RawFd) -> Result<Darwin, i64> {
    let mut d = Darwin::default();
    // SAFETY: `d` is a `struct termios` of Darwin's layout, written by the call.
    match unsafe { tcgetattr(fd, &mut d) } {
        0 => Ok(d),
        _ => Err(last_errno()),
    }
}

/// Answers a terminal call of [`termios_op`] on the terminal `fd`, with the program's memory.
pub(crate) fn termios(fd: RawFd, arg: u64, call: u64, mem: &dyn ProgramMemory) -> i64 {
    let answer = || -> Result<i64, i64> {
        match call {
            termios_op::GET => {
                let bytes = Linux::of(&get(fd)?).bytes();
                write_program(mem, arg, &bytes).ok_or(-crate::links::linux::EFAULT)?;
                Ok(0)
            }
            termios_op::SET | termios_op::SET_DRAINED | termios_op::SET_FLUSHED => {
                let b = mem
                    .read(arg, LINUX_TERMIOS as u64)
                    .ok_or(-crate::links::linux::EFAULT)?;
                let d = Linux::read(&b).onto(&get(fd)?);
                // Darwin's TCSANOW, TCSADRAIN and TCSAFLUSH are 0, 1 and 2, as the calls are.
                let when = (call - termios_op::SET) as i32;
                // SAFETY: `d` is a `struct termios` of Darwin's layout.
                match unsafe { tcsetattr(fd, when, &d) } {
                    0 => Ok(0),
                    _ => Err(last_errno()),
                }
            }
            termios_op::FLUSH => {
                // Linux's queues are 0, 1 and 2; Darwin's are 1, 2 and 3.
                // SAFETY: a plain call on the descriptor.
                match unsafe { tcflush(fd, arg as i32 + 1) } {
                    0 => Ok(0),
                    _ => Err(last_errno()),
                }
            }
            _ => Err(-crate::links::linux::EINVAL),
        }
    };
    answer().unwrap_or_else(|e| e)
}

/// Answers a window size call of [`winsize_op`] on the terminal `fd`.
pub(crate) fn winsize(fd: RawFd, buf: u64, call: u64, mem: &dyn ProgramMemory) -> i64 {
    let mut ws = [0u8; WINSIZE];
    match call {
        winsize_op::GET => {
            // SAFETY: `ws` holds a `struct winsize`, written by the call.
            if unsafe { ioctl(fd, TIOCGWINSZ, ws.as_mut_ptr()) } != 0 {
                return last_errno();
            }
            match write_program(mem, buf, &ws) {
                Some(()) => 0,
                None => -crate::links::linux::EFAULT,
            }
        }
        winsize_op::SET => {
            let Some(b) = mem.read(buf, WINSIZE as u64) else {
                return -crate::links::linux::EFAULT;
            };
            ws.copy_from_slice(&b);
            // SAFETY: `ws` holds a `struct winsize`, read by the call.
            match unsafe { ioctl(fd, TIOCSWINSZ, ws.as_ptr()) } {
                0 => 0,
                _ => last_errno(),
            }
        }
        _ => -crate::links::linux::EINVAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linuxs_settings_read_back_through_darwins() {
        let mut linux = Linux {
            iflag: IFLAG.iter().fold(0, |a, (l, _)| a | l),
            oflag: OFLAG.iter().fold(0, |a, (l, _)| a | l),
            cflag: CFLAG.iter().fold(0, |a, (l, _)| a | l) | B38400,
            lflag: LFLAG.iter().fold(0, |a, (l, _)| a | l),
            cc: [0; LINUX_NCCS],
        };
        for (l, _) in CC {
            linux.cc[*l] = *l as u8 + 1;
        }
        let d = linux.onto(&Darwin::default());
        assert_eq!(Linux::of(&d), linux);
        assert_eq!(Linux::read(&linux.bytes()), linux);
        // Each flag alone lands on its own Darwin bit, and clears it when unset.
        for (table, field) in [(LFLAG, 3), (IFLAG, 0)] {
            for (l, dbit) in table {
                let mut one = Linux::default();
                match field {
                    0 => one.iflag = *l,
                    _ => one.lflag = *l,
                }
                let d = one.onto(&Darwin::default());
                let word = if field == 0 { d.iflag } else { d.lflag };
                assert_eq!(word, *dbit, "{l:#o}");
            }
        }
    }

    #[test]
    fn darwins_bits_linux_lacks_and_its_speeds_are_kept() {
        let now = Darwin {
            iflag: 0x1_0000_0000,
            cflag: 0x300,
            ispeed: 9600,
            ospeed: 9600,
            ..Darwin::default()
        };
        let raw = Linux {
            cflag: 0o60 | 0o200, // CS8 | CREAD
            ..Linux::default()
        };
        let d = raw.onto(&now);
        assert_eq!(d.iflag, 0x1_0000_0000);
        assert_eq!(d.cflag, 0x300 | 0x800);
        assert_eq!((d.ispeed, d.ospeed), (9600, 9600));
        assert_eq!(Linux::of(&d).cflag & CBAUD, B38400);
    }
}
