//! The calls about the process itself: who it is, its limits, its signals' set-up and
//! the system's name. A world's processes (in `proc.rs`; their threads in `thread.rs`)
//! are run by the world's user, uid 0, so each is answered from fixed facts, with no host call.
//! Signals are in `signal.rs`, groups and sessions in `group.rs`.

use crate::{Memory, STAT_SIZE, Sentry, errno, flags, nr, put_u32, put_u64};

/// The process and thread ID of a world's first process, which leads its group and session.
pub const PID: i64 = 1;
/// The stack a world's program is told it may grow to, as Linux's default: 8 MiB.
pub const STACK_LIMIT: u64 = 8 << 20;
/// The descriptors a world's program is told it may open: the sentry's table.
pub const FILES_LIMIT: u64 = crate::FDS as u64;

const RLIMIT_STACK: u64 = 3;
const RLIMIT_NOFILE: u64 = 7;
const RLIM_INFINITY: u64 = u64::MAX;
/// `struct sysinfo` on a 64-bit system: the time, the loads, six memory counts, the processes,
/// two high-memory counts and the unit.
const SYSINFO_SIZE: usize = 112;
const TCGETS: u64 = 0x5401;
const TIOCGWINSZ: u64 = 0x5413;
/// `ENOTTY`: the descriptor is not a terminal. A world's output is captured, never a terminal.
const ENOTTY: i64 = 25;
/// `EPERM`: a limit a world's program may not change.
const EPERM: i64 = 1;
const PR_GET_DUMPABLE: u64 = 3;
const PR_SET_DUMPABLE: u64 = 4;
const PR_SET_NAME: u64 = 15;
const PR_GET_NAME: u64 = 16;
const PR_CAPBSET_READ: u64 = 23;
const PR_SET_VMA: u64 = 0x5356_4d41;
const PR_SET_VMA_ANON_NAME: u64 = 0;
/// The highest capability Linux 6.12 knows, `CAP_CHECKPOINT_RESTORE`.
const CAP_LAST: u64 = 40;
pub(crate) const CLOCK_REALTIME: u64 = 0;
pub(crate) const CLOCK_MONOTONIC: u64 = 1;
pub(crate) const CLOCK_PROCESS_CPUTIME_ID: u64 = 2;
pub(crate) const CLOCK_THREAD_CPUTIME_ID: u64 = 3;
pub(crate) const CLOCK_MONOTONIC_RAW: u64 = 4;
pub(crate) const CLOCK_REALTIME_COARSE: u64 = 5;
pub(crate) const CLOCK_MONOTONIC_COARSE: u64 = 6;
pub(crate) const CLOCK_BOOTTIME: u64 = 7;
pub(crate) const CLOCK_TAI: u64 = 11;
/// `struct statx`.
const STATX_SIZE: usize = 256;
/// `STATX_BASIC_STATS`: what `struct stat` holds.
const STATX_BASIC_STATS: u32 = 0x7ff;
const AT_NO_AUTOMOUNT: u64 = 0x800;
/// `AT_STATX_FORCE_SYNC` and `AT_STATX_DONT_SYNC`: a world's files are always in sync.
const AT_STATX_SYNC: u64 = 0x6000;
/// `struct utsname`: six fields of 65 bytes.
const UTS_FIELD: usize = 65;
/// The capability header's versions (`_LINUX_CAPABILITY_VERSION_1` to `_3`), and how many
/// 12-byte sets each carries.
const CAP_V1: u32 = 0x1998_0330;
const CAP_V2: u32 = 0x2007_1026;
const CAP_V3: u32 = 0x2008_0522;

impl<'a, M: Memory> Sentry<'a, M> {
    /// Answers a call about the process, or `None` when `nr` is not one.
    pub(crate) fn process_call(&mut self, nr: u64, a: [u64; 6]) -> Option<i64> {
        Some(match nr {
            nr::READLINKAT => {
                return self
                    .readlink_exe(a[1], a[2], a[3])
                    .or_else(|| self.readlink_terminal_fd(a[1], a[2], a[3]));
            }
            nr::GETRUSAGE => self.getrusage(a[0], a[1]),
            nr::STATX => self.statx(a[0], a[1], a[2], a[4]),
            nr::GETXATTR | nr::LGETXATTR | nr::FGETXATTR => self.xattr(nr, a[0], -errno::ENODATA),
            nr::LISTXATTR | nr::LLISTXATTR | nr::FLISTXATTR => self.xattr(nr, a[0], 0),
            nr::SETXATTR
            | nr::LSETXATTR
            | nr::FSETXATTR
            | nr::REMOVEXATTR
            | nr::LREMOVEXATTR
            | nr::FREMOVEXATTR => {
                let refused = if self.layer.is_none() {
                    -errno::EROFS
                } else {
                    -errno::ENOTSUP
                };
                self.xattr(nr, a[0], refused)
            }
            // A socket outside the world is a link when the world has a port, and refused when it
            // has none (ADR nz4h). A pair of connected sockets is inside it.
            nr::SOCKET => self.link_socket(a[0], a[1], a[2]),
            // Only a socket pair is a socket, and its calls are answered with the
            // descriptors'; any other descriptor is not: bash asks of its input at start.
            nr::GETSOCKNAME
            | nr::GETPEERNAME
            | nr::GETSOCKOPT
            | nr::SHUTDOWN
            | nr::RECVFROM
            | nr::SENDTO
            | nr::CONNECT
            | nr::SETSOCKOPT => match self.is_open(a[0]) {
                true => -errno::ENOTSOCK,
                false => -errno::EBADF,
            },
            nr::GETUID | nr::GETEUID | nr::GETGID | nr::GETEGID => 0,
            // The process has no supplementary group, so nothing is written and the count is 0;
            // a negative size is `EINVAL`, as Linux gives. npm asks at start.
            nr::GETGROUPS => match (a[0] as i32) < 0 {
                true => -errno::EINVAL,
                false => 0,
            },
            nr::SET_ROBUST_LIST => 0,
            // Restartable sequences need the kernel to rewrite a thread's state on preemption;
            // the C library goes on without them.
            nr::RSEQ => -errno::ENOSYS,
            // A descriptor for a process needs a kernel's; Go waits with `wait4` and signals with
            // `kill` without one.
            nr::PIDFD_OPEN | nr::PIDFD_SEND_SIGNAL => -errno::ENOSYS,
            // LANDLOCK_CREATE_RULESET_VERSION asks whether Landlock exists.
            // Belljar has no Landlock ABI. Never report a ruleset as installed.
            nr::LANDLOCK_CREATE_RULESET if a[..3] == [0, 0, 1] => -errno::ENOSYS,
            // io_uring needs a kernel's queues; libuv falls back to epoll and its thread pool.
            nr::IO_URING_SETUP | nr::IO_URING_ENTER | nr::IO_URING_REGISTER => -errno::ENOSYS,
            // A program that copies a file falls back to `read` and `write` on `ENOSYS`, as the
            // standard library of Rust and `cp` do.
            nr::COPY_FILE_RANGE | nr::SENDFILE | nr::SPLICE => -errno::ENOSYS,
            // `openat2` and `fchmodat2` are newer than a program's fallback: on `ENOSYS`, as a
            // kernel before 5.6 and 6.6 gives, it opens with `openat` (GNU tar's extraction), and
            // the C library changes a mode without following a link by a descriptor of its own.
            nr::OPENAT2 | nr::FCHMODAT2 => -errno::ENOSYS,
            // `tee` copies a pipe's bytes without taking them, which no pipe of a world does:
            // `EINVAL`, as Linux gives for a descriptor that is not a pipe, makes dash's `read`
            // take its line a byte at a time.
            nr::TEE => -errno::EINVAL,
            // No file system of a world reserves space ahead: Go's linker goes on without it, as
            // on a file system that has no `fallocate`.
            nr::FALLOCATE => match self.slot(a[0]) {
                Ok(_) => -errno::ENOTSUP,
                Err(e) => -e,
            },
            nr::PRLIMIT64 => self.prlimit(a[0], a[1], a[2], a[3]),
            nr::UNAME => self.uname(a[0]),
            nr::CAPGET => self.capget(a[0], a[1]),
            // A world has no table of mounts: its `/proc`, `/dev` and `/tmp` are the sentry's own,
            // and its process holds no capability (`capget`), so a mount is refused as Linux
            // refuses one without `CAP_SYS_ADMIN`. apk mounts `/proc` under the root it installs
            // into, and goes on without it.
            nr::MOUNT | nr::UMOUNT2 => -errno::EPERM,
            nr::IOCTL => match a[1] {
                TCGETS | TIOCGWINSZ => -ENOTTY,
                _ => -ENOTTY,
            },
            nr::SCHED_GETAFFINITY => self.affinity(a[1], a[2]),
            nr::PRCTL => self.prctl(a[0], a[1], a[2]),
            nr::CLOCK_GETTIME => self.clock_gettime(a[0], a[1]),
            nr::CLOCK_GETRES => self.clock_getres(a[0], a[1]),
            nr::GETTIMEOFDAY => self.gettimeofday(a[0], a[1]),
            nr::GETCWD => self.getcwd(a[0], a[1]),
            nr::CHDIR => self.chdir(a[0]),
            nr::FCHDIR => self.fchdir(a[0]),
            nr::UMASK => self.set_umask(a[0]),
            nr::SYSINFO => self.sysinfo(a[0]),
            nr::GETRESUID | nr::GETRESGID => self.ids([a[0], a[1], a[2]]),
            // Process groups and sessions.
            nr::GETPGID => self.group_of(a[0] as i64, false),
            nr::GETSID => self.group_of(a[0] as i64, true),
            nr::SETPGID => self.setpgid(a[0] as i64, a[1] as i64),
            nr::SETSID => self.setsid(),
            _ => return None,
        })
    }

    /// `capget`: the world's process holds no capability. An unknown version is answered with the
    /// one this world knows and `EINVAL`, or 0 when no data is asked, as Linux does.
    fn capget(&mut self, header: u64, data: u64) -> i64 {
        let Some(h) = self.mem.bytes_mut(header, 8) else {
            return -errno::EFAULT;
        };
        let version = u32::from_le_bytes(h[..4].try_into().unwrap_or_default());
        let pid = i32::from_le_bytes(h[4..].try_into().unwrap_or_default());
        let sets = match version {
            CAP_V1 => 1,
            CAP_V2 | CAP_V3 => 2,
            _ => {
                h[..4].copy_from_slice(&CAP_V3.to_le_bytes());
                return if data == 0 { 0 } else { -errno::EINVAL };
            }
        };
        if data == 0 {
            return 0;
        }
        if pid < 0 {
            return -errno::EINVAL;
        }
        let named =
            |p: &crate::proc::Proc| p.state != crate::proc::State::Free && p.pid == i64::from(pid);
        if pid != 0 && !self.procs.procs.iter().any(named) {
            return -errno::ESRCH;
        }
        match self.mem.bytes_mut(data, 12 * sets) {
            Some(out) => {
                out.fill(0);
                0
            }
            None => -errno::EFAULT,
        }
    }

    /// `statx`: what `newfstatat` gives for the same path and flags, in `struct statx`.
    /// The stat is written first into the start of the program's buffer, which is 256 bytes, and
    /// then laid out again as `statx` there, so every world and descriptor answers it the same way.
    fn statx(&mut self, dirfd: u64, path: u64, at_flags: u64, buf: u64) -> i64 {
        let known =
            flags::AT_SYMLINK_NOFOLLOW | flags::AT_EMPTY_PATH | AT_NO_AUTOMOUNT | AT_STATX_SYNC;
        if at_flags & !known != 0 {
            return -errno::EINVAL;
        }
        if self.mem.bytes_mut(buf, STATX_SIZE).is_none() {
            return -errno::EFAULT;
        }
        let stat_flags = at_flags & (flags::AT_SYMLINK_NOFOLLOW | flags::AT_EMPTY_PATH);
        match self.syscall(nr::NEWFSTATAT, [dirfd, path, buf, stat_flags, 0, 0]) {
            crate::Step::Return(0) => {}
            crate::Step::Return(e) => return e,
            _ => return -errno::EIO,
        }
        let mut st = [0u8; STAT_SIZE];
        match self.mem.bytes(buf, STAT_SIZE) {
            Some(b) => st.copy_from_slice(b),
            None => return -errno::EFAULT,
        }
        let u64_at = |at: usize| u64::from_le_bytes(st[at..at + 8].try_into().unwrap_or_default());
        let u32_at = |at: usize| u32::from_le_bytes(st[at..at + 4].try_into().unwrap_or_default());
        let Some(out) = self.mem.bytes_mut(buf, STATX_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u32(out, 0, STATX_BASIC_STATS); // stx_mask
        put_u32(out, 4, u32_at(56)); // stx_blksize
        put_u32(out, 16, u32_at(20)); // stx_nlink
        put_u32(out, 20, u32_at(24)); // stx_uid
        put_u32(out, 24, u32_at(28)); // stx_gid
        out[28..30].copy_from_slice(&(u32_at(16) as u16).to_le_bytes()); // stx_mode
        put_u64(out, 32, u64_at(8)); // stx_ino
        put_u64(out, 40, u64_at(48)); // stx_size
        put_u64(out, 48, u64_at(64)); // stx_blocks
        // atime, (btime left 0: not in the mask), ctime, mtime: seconds, then nanoseconds.
        for (to, from) in [(64, 72), (96, 104), (112, 88)] {
            put_u64(out, to, u64_at(from));
            put_u32(out, to + 8, u64_at(from + 8) as u32);
        }
        // A device number is Linux's: the major in bits 8 to 19, the minor in bits 0 to 7 and 20
        // up.
        let split = |dev: u64| {
            (
                ((dev >> 8) & 0xfff) as u32,
                ((dev & 0xff) | ((dev >> 12) & 0xf_ff00)) as u32,
            )
        };
        let (rdev_major, rdev_minor) = split(u64_at(32));
        let (dev_major, dev_minor) = split(u64_at(0));
        put_u32(out, 128, rdev_major); // stx_rdev_major
        put_u32(out, 132, rdev_minor); // stx_rdev_minor
        put_u32(out, 136, dev_major); // stx_dev_major
        put_u32(out, 140, dev_minor); // stx_dev_minor
        0
    }

    /// An extended attribute call: the image and the layer keep none, so once the
    /// path or descriptor is found, the answer is `found`: `ENODATA` for one asked by name, an
    /// empty list, or the refusal of a change.
    fn xattr(&mut self, nr: u64, target: u64, found: i64) -> i64 {
        let by_fd = matches!(
            nr,
            nr::FGETXATTR | nr::FLISTXATTR | nr::FSETXATTR | nr::FREMOVEXATTR
        );
        let nofollow = matches!(
            nr,
            nr::LGETXATTR | nr::LLISTXATTR | nr::LSETXATTR | nr::LREMOVEXATTR
        );
        let exists = if by_fd {
            if self.is_open(target) {
                0
            } else {
                -errno::EBADF
            }
        } else {
            let at_flags = if nofollow {
                flags::AT_SYMLINK_NOFOLLOW
            } else {
                0
            };
            match self.syscall(nr::FACCESSAT2, [flags::AT_FDCWD, target, 0, at_flags, 0, 0]) {
                crate::Step::Return(r) => r,
                _ => -errno::EIO,
            }
        };
        if exists != 0 { exists } else { found }
    }

    /// `prlimit64` of the world's process: the stack and the descriptors have their limits, the
    /// rest none. A change is refused with `EPERM`.
    fn prlimit(&mut self, pid: u64, resource: u64, new: u64, old: u64) -> i64 {
        if pid != 0 && pid as i64 != PID {
            return -errno::ESRCH;
        }
        if new != 0 {
            return -EPERM;
        }
        if old == 0 {
            return 0;
        }
        let (cur, max) = match resource {
            RLIMIT_STACK => (STACK_LIMIT, RLIM_INFINITY),
            RLIMIT_NOFILE => (FILES_LIMIT, FILES_LIMIT),
            0..=15 => (RLIM_INFINITY, RLIM_INFINITY),
            _ => return -errno::EINVAL,
        };
        let Some(out) = self.mem.bytes_mut(old, 16) else {
            return -errno::EFAULT;
        };
        put_u64(out, 0, cur);
        put_u64(out, 8, max);
        0
    }

    /// `uname`: Linux on aarch64, named `belljar`.
    fn uname(&mut self, buf: u64) -> i64 {
        let Some(out) = self.mem.bytes_mut(buf, 6 * UTS_FIELD) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        let fields: [&[u8]; 6] = [
            b"Linux",
            b"belljar",
            b"6.12.0-belljar",
            b"#1 SMP",
            b"aarch64",
            b"(none)",
        ];
        for (i, f) in fields.iter().enumerate() {
            out[i * UTS_FIELD..i * UTS_FIELD + f.len()].copy_from_slice(f);
        }
        0
    }

    /// `getresuid` and `getresgid`: the real, effective and saved IDs, each 0, as the world runs as
    /// root. Every pointer must be the program's.
    fn ids(&mut self, at: [u64; 3]) -> i64 {
        for p in at {
            match self.mem.bytes_mut(p, 4) {
                Some(out) => out.fill(0),
                None => return -errno::EFAULT,
            }
        }
        0
    }

    /// `sysinfo`: the time since the world's start, the memory the world may use and how much is
    /// free, and its threads. There is no swap and no load, and the unit is a byte.
    fn sysinfo(&mut self, at: u64) -> i64 {
        let ram = self
            .mem
            .measure_ram()
            .unwrap_or(crate::Ram { total: 0, free: 0 });
        let uptime = self.clock_of(CLOCK_MONOTONIC).unwrap_or(0) / 1_000_000_000;
        let procs = self.threads() as u16;
        let Some(out) = self.mem.bytes_mut(at, SYSINFO_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, uptime as u64);
        put_u64(out, 32, ram.total);
        put_u64(out, 40, ram.free);
        out[80..82].copy_from_slice(&procs.to_le_bytes());
        out[104..108].copy_from_slice(&1u32.to_le_bytes());
        0
    }

    /// `prctl`: the options a C library and its programs ask at start-up. A name is accepted and
    /// read back as `program`; the process is dumpable; every capability is in the bounding set.
    /// Any other option is `EINVAL`, as Linux answers an option it does not know.
    fn prctl(&mut self, option: u64, arg: u64, arg3: u64) -> i64 {
        match option {
            PR_SET_NAME | PR_SET_DUMPABLE => 0,
            PR_GET_DUMPABLE => 1,
            PR_GET_NAME => match self.mem.bytes_mut(arg, 16) {
                Some(out) => {
                    out.fill(0);
                    out[..7].copy_from_slice(b"program");
                    0
                }
                None => -errno::EFAULT,
            },
            PR_CAPBSET_READ if arg <= CAP_LAST => 1,
            // Naming an anonymous mapping, which the C library does for its arenas: there is no
            // `/proc/self/maps` to show a name in, so it is accepted and kept by nobody.
            PR_SET_VMA if arg == PR_SET_VMA_ANON_NAME && arg3 != 0 => 0,
            _ => -errno::EINVAL,
        }
    }

    /// The clock `id` now, in nanoseconds: the wall clock for the real-time clocks, the time since
    /// the run's start for the others. `None` for a clock Linux does not have.
    pub(crate) fn clock_of(&self, id: u64) -> Option<i64> {
        let since_start = self.clock_ns().saturating_sub(self.clock.epoch_ns);
        match id {
            CLOCK_REALTIME | CLOCK_REALTIME_COARSE | CLOCK_TAI => Some(self.clock_ns()),
            CLOCK_MONOTONIC
            | CLOCK_PROCESS_CPUTIME_ID
            | CLOCK_THREAD_CPUTIME_ID
            | CLOCK_MONOTONIC_RAW
            | CLOCK_MONOTONIC_COARSE
            | CLOCK_BOOTTIME => Some(since_start),
            _ => None,
        }
    }

    /// Writes `ns` as a `struct timespec` (seconds, nanoseconds) or, with `micro`, a
    /// `struct timeval` (seconds, microseconds) at `at`.
    fn write_time(&mut self, at: u64, ns: i64, micro: bool) -> i64 {
        let Some(out) = self.mem.bytes_mut(at, 16) else {
            return -errno::EFAULT;
        };
        let (secs, rest) = (ns.div_euclid(1_000_000_000), ns.rem_euclid(1_000_000_000));
        put_u64(out, 0, secs as u64);
        put_u64(out, 8, if micro { rest / 1000 } else { rest } as u64);
        0
    }

    /// `clock_gettime`, from the guest counter.
    fn clock_gettime(&mut self, id: u64, at: u64) -> i64 {
        match self.clock_of(id) {
            Some(ns) => self.write_time(at, ns, false),
            None => -errno::EINVAL,
        }
    }

    /// `clock_getres`: the counter's tick, rounded up to a nanosecond.
    fn clock_getres(&mut self, id: u64, at: u64) -> i64 {
        if self.clock_of(id).is_none() {
            return -errno::EINVAL;
        }
        if at == 0 {
            return 0;
        }
        let tick = 1_000_000_000u64.div_ceil(self.clock.frequency.max(1)) as i64;
        self.write_time(at, tick, false)
    }

    /// `gettimeofday`: the wall clock in microseconds. A time zone, if asked for, is UTC.
    fn gettimeofday(&mut self, tv: u64, tz: u64) -> i64 {
        if tv != 0 {
            let now = self.clock_ns();
            let r = self.write_time(tv, now, true);
            if r != 0 {
                return r;
            }
        }
        if tz != 0 {
            match self.mem.bytes_mut(tz, 8) {
                Some(out) => out.fill(0),
                None => return -errno::EFAULT,
            }
        }
        0
    }

    /// `sched_getaffinity`: one processor, the world's vCPU.
    fn affinity(&mut self, len: u64, mask: u64) -> i64 {
        if len < 8 || len % 8 != 0 {
            return -errno::EINVAL;
        }
        let Some(out) = self.mem.bytes_mut(mask, 8) else {
            return -errno::EFAULT;
        };
        let mask = if self.cpus >= 64 {
            u64::MAX
        } else {
            (1u64 << self.cpus) - 1
        };
        put_u64(out, 0, mask);
        8
    }
}
