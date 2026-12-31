//! Guest pseudo-terminals: `/dev/ptmx` (or `/dev/pts/ptmx`) allocates a pair backed by two
//! pipes in the sentry's table, unlocked via `TIOCSPTLCK` and opened by name at `/dev/pts/1` to
//! `/dev/pts/16` (or directly via `TIOCGPTPEER`). Index 0 (`/dev/pts/0`) remains reserved for a
//! caller-provided host terminal (`terminal.rs`).

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::pipe::{Pieces, UIO_MAXIOV};
use crate::{
    Memory, STAT_SIZE, STATFS_SIZE, Sentry, Slot, Step, errno, flags, nr, put_u32, put_u64,
};

/// Maximum concurrent guest pseudo-terminal pairs in a world.
pub const MAX_PTYS: usize = 16;

/// Linux `DEVPTS_SUPER_MAGIC`, checked by glibc `grantpt` via `statfs`/`fstatfs`.
const DEVPTS_SUPER_MAGIC: u64 = 0x1cd1;
/// Device numbers matching Linux `devpts` (major 136) and `/dev/ptmx` (5:2).
const PTS_DEV: u64 = 0x18;
const PTS_MODE: u32 = 0o020000 | 0o620;
const PTMX_MODE: u32 = 0o020000 | 0o666;
const PTS_DIR_MODE: u32 = 0o040000 | 0o755;
const ENOTTY: i64 = 25;
const ENFILE: i64 = 23;

/// Terminal and PTY `ioctl` request numbers on aarch64 Linux.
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
const FIONREAD: u64 = 0x541b;
const FIONBIO: u64 = 0x5421;
const TIOCNOTTY: u64 = 0x5422;
const TIOCGSID: u64 = 0x5429;
const TIOCGPTN: u64 = 0x8004_5430;
const TIOCSPTLCK: u64 = 0x4004_5431;
const TIOCGPTLCK: u64 = 0x8004_5439;
const TIOCGPTPEER: u64 = 0x5441;
const FIONCLEX: u64 = 0x5450;
const FIOCLEX: u64 = 0x5451;
const TCGETS2: u64 = 0x802c_542a;
const TCSETS2: u64 = 0x402c_542b;
const TCSETSW2: u64 = 0x402c_542c;
const TCSETSF2: u64 = 0x402c_542d;

const SPEEDS_AT: u64 = 36;
const SPEED: u32 = 38_400;
const SELF_FD: &[u8] = b"/proc/self/fd/";
const PTMX_PATH: &[u8] = b"/dev/ptmx";
const PTS_PTMX_PATH: &[u8] = b"/dev/pts/ptmx";
const PTS_DIR_PATH: &[u8] = b"/dev/pts";
const PTS_PREFIX: &[u8] = b"/dev/pts/";

/// Default Linux `struct termios` (36 bytes): ICRNL|IXON, OPOST|ONLCR, B38400|CS8|CREAD,
/// ISIG|ICANON|ECHO|ECHOE|ECHOK|IEXTEN, and standard control characters.
const DEFAULT_TERMIOS: [u8; 36] = [
    0x00, 0x05, 0x00, 0x00, // c_iflag = ICRNL | IXON
    0x05, 0x00, 0x00, 0x00, // c_oflag = OPOST | ONLCR
    0xbf, 0x00, 0x00, 0x00, // c_cflag = B38400 | CS8 | CREAD
    0x3b, 0x80, 0x00, 0x00, // c_lflag = ISIG | ICANON | ECHO | ECHOE | ECHOK | IEXTEN
    0x00, // c_line
    // c_cc[19]: VINTR, VQUIT, VERASE, VKILL, VEOF, VTIME, VMIN, VSWTC, VSTART, VSTOP,
    // VSUSP, VEOL, VREPRINT, VDISCARD, VWERASE, VLNEXT, VEOL2, 0, 0
    3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0,
];

/// Default `struct winsize`: 24 rows, 80 columns, 0x0 pixels.
const DEFAULT_WINSIZE: [u8; 8] = [24, 0, 80, 0, 0, 0, 0, 0];

/// One guest pseudo-terminal pair. All zeroes is free ([`Pty::FREE`]).
#[derive(Clone, Copy)]
pub(crate) struct Pty {
    pub(crate) used: bool,
    /// Locked against opening the slave until `TIOCSPTLCK` clears it.
    pub(crate) locked: bool,
    /// Pipe index carrying bytes from master to slave.
    pub(crate) m2s: u16,
    /// Pipe index carrying bytes from slave to master.
    pub(crate) s2m: u16,
    /// Whether the master description is still open.
    pub(crate) master_open: bool,
    /// Open slave descriptions.
    pub(crate) slave_opens: u16,
    /// Whether at least one slave has been opened since creation.
    pub(crate) slave_ever_opened: bool,
    pub(crate) termios: [u8; 36],
    pub(crate) winsize: [u8; 8],
    pub(crate) pgrp: i32,
}

impl Pty {
    /// A free PTY entry, all zeroes.
    pub(crate) const FREE: Pty = Pty {
        used: false,
        locked: false,
        m2s: 0,
        s2m: 0,
        master_open: false,
        slave_opens: 0,
        slave_ever_opened: false,
        termios: [0; 36],
        winsize: [0; 8],
        pgrp: 0,
    };
}

/// Which virtual PTY path a guest path names.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PtyPath {
    Ptmx,
    PtsDir,
    /// Slave index `0..MAX_PTYS` (representing `/dev/pts/1` .. `/dev/pts/16`).
    Slave(usize),
}

fn parse_pty_path(path: &[u8]) -> Option<PtyPath> {
    if path == PTMX_PATH || path == PTS_PTMX_PATH {
        return Some(PtyPath::Ptmx);
    }
    if path == PTS_DIR_PATH || path == PTS_PREFIX {
        return Some(PtyPath::PtsDir);
    }
    let digits = path.strip_prefix(PTS_PREFIX)?;
    if digits.is_empty() || digits.len() > 3 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    let mut n = 0usize;
    for &d in digits {
        n = n * 10 + usize::from(d - b'0');
    }
    if n == 0 || n > MAX_PTYS {
        return None;
    }
    Some(PtyPath::Slave(n - 1))
}

/// Formats `/dev/pts/<num>` (for `1 <= num <= MAX_PTYS`) into `buf` and returns its length.
fn format_pts_name(num: usize, buf: &mut [u8; 16]) -> usize {
    buf[..PTS_PREFIX.len()].copy_from_slice(PTS_PREFIX);
    let mut len = PTS_PREFIX.len();
    if num >= 10 {
        buf[len] = b'0' + (num / 10) as u8;
        len += 1;
    }
    buf[len] = b'0' + (num % 10) as u8;
    len += 1;
    len
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Answers path-based calls naming `/dev/ptmx`, `/dev/pts`, or `/dev/pts/1..=MAX_PTYS`.
    pub(crate) fn pty_by_name(&mut self, nr: u64, a: [u64; 6]) -> Option<i64> {
        let path_arg = if nr == nr::STATFS { a[0] } else { a[1] };
        if self.mem.bytes(path_arg, 5) != Some(&b"/dev/"[..]) {
            return None;
        }
        let target = {
            let path = self.path(path_arg).ok()?;
            parse_pty_path(path)?
        };
        Some(match (nr, target) {
            (nr::OPENAT, PtyPath::Ptmx) => self.open_ptmx(a[2]),
            (nr::OPENAT, PtyPath::Slave(i)) => self.open_pts(i, a[2]),
            (nr::OPENAT, PtyPath::PtsDir) => return None,
            (nr::NEWFSTATAT, PtyPath::Ptmx) => self.write_ptmx_stat(a[2]),
            (nr::NEWFSTATAT, PtyPath::PtsDir) => self.write_pts_dir_stat(a[2]),
            (nr::NEWFSTATAT, PtyPath::Slave(i)) => {
                if self.ptys[i].used && self.ptys[i].master_open {
                    self.write_pts_stat(i + 1, a[2])
                } else {
                    -errno::ENOENT
                }
            }
            (nr::FACCESSAT | nr::FACCESSAT2, PtyPath::Ptmx) => {
                if a[2] & 1 != 0 {
                    -errno::EACCES
                } else {
                    0
                }
            }
            (nr::FACCESSAT | nr::FACCESSAT2, PtyPath::PtsDir) => {
                if a[2] & 2 != 0 {
                    -errno::EACCES
                } else {
                    0
                }
            }
            (nr::FACCESSAT | nr::FACCESSAT2, PtyPath::Slave(i)) => {
                if !self.ptys[i].used || !self.ptys[i].master_open {
                    -errno::ENOENT
                } else if a[2] & 1 != 0 {
                    -errno::EACCES
                } else {
                    0
                }
            }
            (nr::STATFS, PtyPath::PtsDir | PtyPath::Ptmx) => self.write_devpts_statfs(a[1]),
            (nr::STATFS, PtyPath::Slave(i)) => {
                if self.ptys[i].used && self.ptys[i].master_open {
                    self.write_devpts_statfs(a[1])
                } else {
                    -errno::ENOENT
                }
            }
            (nr::FCHMODAT | nr::FCHOWNAT, PtyPath::Slave(i)) => {
                if self.ptys[i].used && self.ptys[i].master_open {
                    0
                } else {
                    -errno::ENOENT
                }
            }
            _ => return None,
        })
    }

    fn open_ptmx(&mut self, oflags: u64) -> i64 {
        if oflags & flags::DIRECTORY != 0 {
            return -errno::ENOTDIR;
        }
        let Some(idx) = self.ptys.iter().position(|p| !p.used) else {
            return -errno::ENOSPC;
        };
        let Some((m2s, s2m)) = self.two_free_pipes() else {
            return -ENFILE;
        };
        if !self.mem.back_pipe(m2s) || !self.mem.back_pipe(s2m) {
            return -errno::ENOMEM;
        }
        let fd = match self.install(Slot::Pty {
            pty: idx as u8,
            master: true,
        }) {
            Ok(fd) => fd,
            Err(e) => return -e,
        };
        self.start_pipe(m2s);
        self.start_pipe(s2m);
        self.ptys[idx] = Pty {
            used: true,
            locked: true,
            m2s: m2s as u16,
            s2m: s2m as u16,
            master_open: true,
            slave_opens: 0,
            slave_ever_opened: false,
            termios: DEFAULT_TERMIOS,
            winsize: DEFAULT_WINSIZE,
            pgrp: 0,
        };
        if oflags & O_NONBLOCK != 0
            && let Some(d) = self.desc_index(fd as u64)
            && let Some(desc) = self.desc_at_mut(d)
        {
            desc.nonblock = true;
        }
        fd as i64
    }

    fn open_pts(&mut self, idx: usize, oflags: u64) -> i64 {
        if oflags & flags::DIRECTORY != 0 {
            return -errno::ENOTDIR;
        }
        let pty = self.ptys[idx];
        if !pty.used || !pty.master_open {
            return -errno::ENOENT;
        }
        if pty.locked {
            return -errno::EIO;
        }
        let fd = match self.install(Slot::Pty {
            pty: idx as u8,
            master: false,
        }) {
            Ok(fd) => fd,
            Err(e) => return -e,
        };
        let pty = &mut self.ptys[idx];
        let reopen_pipes = pty.slave_opens == 0 && pty.slave_ever_opened;
        pty.slave_opens = pty.slave_opens.saturating_add(1);
        pty.slave_ever_opened = true;
        let (m2s, s2m) = (usize::from(pty.m2s), usize::from(pty.s2m));
        if reopen_pipes {
            self.pipe_reopen_end(m2s, false);
            self.pipe_reopen_end(s2m, true);
        }
        if oflags & O_NONBLOCK != 0
            && let Some(d) = self.desc_index(fd as u64)
            && let Some(desc) = self.desc_at_mut(d)
        {
            desc.nonblock = true;
        }
        fd as i64
    }

    /// Last description of a PTY master or slave closed.
    pub(crate) fn pty_closed(&mut self, idx: u8, master: bool) {
        let i = usize::from(idx);
        if i >= MAX_PTYS || !self.ptys[i].used {
            return;
        }
        let (m2s, s2m) = (usize::from(self.ptys[i].m2s), usize::from(self.ptys[i].s2m));
        if master {
            if !self.ptys[i].master_open {
                return;
            }
            self.ptys[i].master_open = false;
            self.pipe_end_closed(m2s, true);
            self.pipe_end_closed(s2m, false);
            if !self.ptys[i].slave_ever_opened {
                // Release the reserved slave ends so both pipes return to the pool.
                self.pipe_end_closed(m2s, false);
                self.pipe_end_closed(s2m, true);
                self.ptys[i] = Pty::FREE;
            } else if self.ptys[i].slave_opens == 0 {
                self.ptys[i] = Pty::FREE;
            }
        } else {
            self.ptys[i].slave_opens = self.ptys[i].slave_opens.saturating_sub(1);
            if self.ptys[i].slave_opens == 0 {
                self.pipe_end_closed(m2s, false);
                self.pipe_end_closed(s2m, true);
                if !self.ptys[i].master_open {
                    self.ptys[i] = Pty::FREE;
                }
            }
        }
    }

    /// The `(rx, tx)` pipe indices for a PTY end.
    pub(crate) fn pty_pipes(&self, idx: u8, master: bool) -> (usize, usize) {
        let p = &self.ptys[usize::from(idx)];
        if master {
            (usize::from(p.s2m), usize::from(p.m2s))
        } else {
            (usize::from(p.m2s), usize::from(p.s2m))
        }
    }

    /// Poll readiness for a guest PTY end.
    pub(crate) fn pty_poll_events(&self, idx: u8, master: bool, asked: u32) -> u32 {
        use crate::event::{EPOLLERR, EPOLLHUP, EPOLLIN, EPOLLOUT, EPOLLRDNORM, EPOLLWRNORM};
        let (rx, tx) = self.pty_pipes(idx, master);
        let (readable, _, rx_hung_up) = self.pipe_events(rx, false);
        let (_, writable, tx_broken) = self.pipe_events(tx, true);
        let read = asked & (EPOLLIN | EPOLLRDNORM);
        let write = asked & (EPOLLOUT | EPOLLWRNORM);
        let mut r = 0;
        if readable {
            r |= read;
        }
        if writable && !tx_broken {
            r |= write;
        }
        if rx_hung_up {
            r |= EPOLLHUP;
        }
        if tx_broken && !rx_hung_up {
            r |= EPOLLERR;
        }
        r
    }

    /// Answers a descriptor-based syscall on a guest PTY end.
    pub(crate) fn on_pty(
        &mut self,
        idx: u8,
        master: bool,
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        let i = usize::from(idx);
        let (rx, tx) = self.pty_pipes(idx, master);
        Some(match nr {
            nr::READ => {
                if master
                    && self.ptys[i].slave_ever_opened
                    && self.ptys[i].slave_opens == 0
                    && self.pipes_waiting(rx) == 0
                {
                    return Some(Step::Return(-errno::EIO));
                }
                self.pipe_read(rx, nonblock, a[1], a[2])
            }
            nr::WRITE => {
                if !master && !self.ptys[i].master_open {
                    return Some(Step::Return(-errno::EIO));
                }
                self.pipe_write(tx, nonblock, Pieces::One(a[1], a[2]), false)
            }
            nr::WRITEV if a[2] > UIO_MAXIOV => Step::Return(-errno::EINVAL),
            nr::WRITEV => {
                if !master && !self.ptys[i].master_open {
                    return Some(Step::Return(-errno::EIO));
                }
                self.pipe_write(tx, nonblock, Pieces::Vector(a[1], a[2]), false)
            }
            nr::PREAD64 | nr::PWRITE64 | nr::LSEEK | nr::FADVISE64 => Step::Return(-errno::ESPIPE),
            nr::FSTAT => Step::Return(if master {
                self.write_ptmx_stat(a[1])
            } else {
                self.write_pts_stat(i + 1, a[1])
            }),
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(a[1]) => {
                Step::Return(if master {
                    self.write_ptmx_stat(a[2])
                } else {
                    self.write_pts_stat(i + 1, a[2])
                })
            }
            nr::NEWFSTATAT => return None,
            nr::FSTATFS => Step::Return(self.write_devpts_statfs(a[1])),
            nr::FCHMOD | nr::FCHOWN => Step::Return(0),
            nr::GETDENTS64 => Step::Return(-errno::ENOTDIR),
            nr::FSYNC | nr::FDATASYNC | nr::FTRUNCATE => Step::Return(-errno::EINVAL),
            nr::IOCTL => Step::Return(self.pty_ioctl(i, master, a[0], a[1], a[2])),
            _ => return None,
        })
    }

    fn pty_ioctl(&mut self, i: usize, master: bool, fd: u64, request: u64, arg: u64) -> i64 {
        let (rx, _) = self.pty_pipes(i as u8, master);
        match request {
            TCGETS => {
                let termios = self.ptys[i].termios;
                match self.mem.bytes_mut(arg, 36) {
                    Some(out) => {
                        out.copy_from_slice(&termios);
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            TCSETS | TCSETSW | TCSETSF | TCSETS2 | TCSETSW2 | TCSETSF2 => {
                match self.mem.bytes(arg, 36) {
                    Some(src) => {
                        self.ptys[i].termios.copy_from_slice(src);
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            TCGETS2 => {
                let termios = self.ptys[i].termios;
                match self.mem.bytes_mut(arg, 44) {
                    Some(out) => {
                        out[..36].copy_from_slice(&termios);
                        out[SPEEDS_AT as usize..SPEEDS_AT as usize + 4]
                            .copy_from_slice(&SPEED.to_le_bytes());
                        out[SPEEDS_AT as usize + 4..].copy_from_slice(&SPEED.to_le_bytes());
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            TIOCGWINSZ => {
                let winsize = self.ptys[i].winsize;
                match self.mem.bytes_mut(arg, 8) {
                    Some(out) => {
                        out.copy_from_slice(&winsize);
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            TIOCSWINSZ => match self.mem.bytes(arg, 8) {
                Some(src) => {
                    self.ptys[i].winsize.copy_from_slice(src);
                    0
                }
                None => -errno::EFAULT,
            },
            TIOCGPTN if master => self.put_i32(arg, (i + 1) as i32),
            TIOCSPTLCK if master => match self.mem.bytes(arg, 4) {
                Some(b) => {
                    let val = i32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    self.ptys[i].locked = val != 0;
                    0
                }
                None => -errno::EFAULT,
            },
            TIOCGPTLCK if master => self.put_i32(arg, i32::from(self.ptys[i].locked)),
            TIOCGPTPEER if master => {
                let oflags = arg;
                let new_fd = self.open_pts(i, oflags);
                if new_fd >= 0 {
                    self.mark_cloexec(new_fd, oflags & O_CLOEXEC != 0);
                }
                new_fd
            }
            TCFLSH if arg <= 2 => 0,
            TCFLSH => -errno::EINVAL,
            TCSBRK | TCXONC | TIOCSCTTY | TIOCNOTTY => 0,
            TIOCGPGRP => {
                let pgrp = if self.ptys[i].pgrp != 0 {
                    self.ptys[i].pgrp
                } else {
                    self.procs.procs[self.procs.cur].pgid as i32
                };
                self.put_i32(arg, pgrp)
            }
            TIOCSPGRP => match self.mem.bytes(arg, 4) {
                None => -errno::EFAULT,
                Some(b) => {
                    let group = i64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                    if group <= 0 {
                        -errno::EINVAL
                    } else if self.procs_in_group(group) == 0 {
                        -errno::EPERM
                    } else {
                        self.ptys[i].pgrp = group as i32;
                        0
                    }
                }
            },
            TIOCGSID => self.put_i32(arg, self.procs.procs[self.procs.cur].sid as i32),
            FIONREAD => {
                let waiting = self.pipes_waiting(rx);
                match self.mem.bytes_mut(arg, 4) {
                    Some(out) => {
                        out.copy_from_slice(&waiting.to_le_bytes());
                        0
                    }
                    None => -errno::EFAULT,
                }
            }
            FIONBIO => match self.mem.bytes(arg, 4) {
                Some(b) => {
                    let on = b.iter().any(|&x| x != 0);
                    match self.desc_index(fd).and_then(|d| self.desc_at_mut(d)) {
                        Some(desc) => {
                            desc.nonblock = on;
                            0
                        }
                        None => -errno::EBADF,
                    }
                }
                None => -errno::EFAULT,
            },
            FIOCLEX | FIONCLEX => {
                self.mark_cloexec(fd as i64, request == FIOCLEX);
                0
            }
            _ => -ENOTTY,
        }
    }

    /// `readlinkat` of `/proc/self/fd/N` when `N` is a guest PTY master or slave.
    pub(crate) fn readlink_pty_fd(&mut self, path: u64, buf: u64, size: u64) -> Option<i64> {
        if self.mem.bytes(path, SELF_FD.len())? != SELF_FD {
            return None;
        }
        let fd = {
            let name = self.path(path).ok()?;
            let digits = &name[SELF_FD.len()..];
            if digits.is_empty() || digits.len() > 4 || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            digits
                .iter()
                .fold(0u64, |n, d| n * 10 + u64::from(d - b'0'))
        };
        let Slot::Pty { pty, master } = self.desc_index(fd).and_then(|d| self.desc_at(d))?.slot
        else {
            return None;
        };
        if (size as i64) <= 0 {
            return Some(-errno::EINVAL);
        }
        let mut storage = [0u8; 16];
        let target = if master {
            PTMX_PATH
        } else {
            let len = format_pts_name(usize::from(pty) + 1, &mut storage);
            &storage[..len]
        };
        let n = target
            .len()
            .min(usize::try_from(size).unwrap_or(usize::MAX));
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return Some(-errno::EFAULT);
        };
        out.copy_from_slice(&target[..n]);
        Some(n as i64)
    }

    fn write_ptmx_stat(&mut self, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, 6); // st_dev: devtmpfs
        put_u64(out, 8, 2); // st_ino
        put_u32(out, 16, PTMX_MODE); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 32, (5 << 8) | 2); // st_rdev: 5:2
        put_u32(out, 56, 4096); // st_blksize
        0
    }

    fn write_pts_dir_stat(&mut self, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, PTS_DEV); // st_dev: devpts
        put_u64(out, 8, 1); // st_ino
        put_u32(out, 16, PTS_DIR_MODE); // st_mode
        put_u32(out, 20, 2); // st_nlink
        put_u32(out, 56, 4096); // st_blksize
        0
    }

    fn write_pts_stat(&mut self, num: usize, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STAT_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, PTS_DEV); // st_dev: devpts
        put_u64(out, 8, (num + 3) as u64); // st_ino: N + 3
        put_u32(out, 16, PTS_MODE); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 32, (136 << 8) | (num as u64)); // st_rdev: 136:N
        put_u32(out, 56, 1024); // st_blksize
        0
    }

    fn write_devpts_statfs(&mut self, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, STATFS_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, DEVPTS_SUPER_MAGIC); // f_type
        put_u64(out, 8, 4096); // f_bsize
        put_u64(out, 64, 255); // f_namelen
        put_u64(out, 72, 4096); // f_frsize
        0
    }
}
