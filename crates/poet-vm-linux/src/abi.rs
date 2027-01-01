//! Linux aarch64 syscall numbers, error numbers, flags, and 32-bit `int` argument truncation.

/// Linux system call numbers for aarch64 (the generic table).
pub mod nr {
    /// `futex`.
    pub const FUTEX: u64 = 98;
    /// `nanosleep`.
    pub const NANOSLEEP: u64 = 101;
    /// `clock_nanosleep`.
    pub const CLOCK_NANOSLEEP: u64 = 115;
    /// `sched_setaffinity`.
    pub const SCHED_SETAFFINITY: u64 = 122;
    /// `sched_getscheduler`.
    pub const SCHED_GETSCHEDULER: u64 = 120;
    /// `sched_getparam`.
    pub const SCHED_GETPARAM: u64 = 121;
    /// `sched_yield`.
    pub const SCHED_YIELD: u64 = 124;
    /// `ppoll`.
    pub const PPOLL: u64 = 73;
    /// `pselect6(nfds, readfds, writefds, exceptfds, timeout, sigmask)`.
    pub const PSELECT6: u64 = 72;
    /// `inotify_init1(flags)`.
    pub const INOTIFY_INIT1: u64 = 26;
    /// `inotify_add_watch(fd, path, mask)`.
    pub const INOTIFY_ADD_WATCH: u64 = 27;
    /// `inotify_rm_watch(fd, wd)`.
    pub const INOTIFY_RM_WATCH: u64 = 28;
    /// `eventfd2(initval, flags)`.
    pub const EVENTFD2: u64 = 19;
    /// `epoll_create1(flags)`.
    pub const EPOLL_CREATE1: u64 = 20;
    /// `epoll_ctl(epfd, op, fd, event)`.
    pub const EPOLL_CTL: u64 = 21;
    /// `epoll_pwait(epfd, events, maxevents, timeout, sigmask, sigsetsize)`.
    pub const EPOLL_PWAIT: u64 = 22;
    /// `epoll_pwait2(epfd, events, maxevents, timeout, sigmask, sigsetsize)`.
    pub const EPOLL_PWAIT2: u64 = 441;
    /// `getsockopt(fd, level, name, value, len)`.
    pub const GETSOCKOPT: u64 = 209;
    /// `shutdown(fd, how)`.
    pub const SHUTDOWN: u64 = 210;
    /// `capget(header, data)`.
    pub const CAPGET: u64 = 90;
    /// `mount(source, target, type, flags, data)`, answered `EPERM`.
    pub const MOUNT: u64 = 40;
    /// `umount2(target, flags)`, answered `EPERM`.
    pub const UMOUNT2: u64 = 39;
    /// `io_uring_setup`, answered `ENOSYS`.
    pub const IO_URING_SETUP: u64 = 425;
    /// `io_uring_enter`.
    pub const IO_URING_ENTER: u64 = 426;
    /// `io_uring_register`.
    pub const IO_URING_REGISTER: u64 = 427;
    /// `clone`.
    pub const CLONE: u64 = 220;
    /// `clone3`.
    pub const CLONE3: u64 = 435;
    /// `pidfd_open(pid, flags)`, answered `ENOSYS`.
    pub const PIDFD_OPEN: u64 = 434;
    /// `landlock_create_ruleset`. Only the ABI version probe is answered.
    pub const LANDLOCK_CREATE_RULESET: u64 = 444;
    /// `pidfd_send_signal(pidfd, sig, info, flags)`, answered `ENOSYS`.
    pub const PIDFD_SEND_SIGNAL: u64 = 424;
    /// `getcwd`.
    pub const GETCWD: u64 = 17;
    /// `chdir(path)`.
    pub const CHDIR: u64 = 49;
    /// `fchdir(fd)`.
    pub const FCHDIR: u64 = 50;
    /// `umask(mask)`.
    pub const UMASK: u64 = 166;
    /// `linkat(olddirfd, old, newdirfd, new, flags)`.
    pub const LINKAT: u64 = 37;
    /// `fchownat(dirfd, path, uid, gid, flags)`.
    pub const FCHOWNAT: u64 = 54;
    /// `fchown(fd, uid, gid)`.
    pub const FCHOWN: u64 = 55;
    /// `copy_file_range`, `sendfile` and `splice`: not carried.
    pub const COPY_FILE_RANGE: u64 = 285;
    /// `openat2(dirfd, path, how, size)`, answered `ENOSYS`.
    pub const OPENAT2: u64 = 437;
    /// `fchmodat2(dirfd, path, mode, flags)`, answered `ENOSYS`.
    pub const FCHMODAT2: u64 = 452;
    /// `sendfile`.
    pub const SENDFILE: u64 = 71;
    /// `splice`.
    pub const SPLICE: u64 = 76;
    /// `tee(fd_in, fd_out, len, flags)`, answered `EINVAL`.
    pub const TEE: u64 = 77;
    /// `getrusage(who, usage)`.
    pub const GETRUSAGE: u64 = 165;
    /// `mknodat`.
    pub const MKNODAT: u64 = 33;
    /// `mkdirat`.
    pub const MKDIRAT: u64 = 34;
    /// `unlinkat`.
    pub const UNLINKAT: u64 = 35;
    /// `symlinkat`.
    pub const SYMLINKAT: u64 = 36;
    /// `renameat`.
    pub const RENAMEAT: u64 = 38;
    /// `truncate(path, length)`.
    pub const TRUNCATE: u64 = 45;
    /// `ftruncate`.
    pub const FTRUNCATE: u64 = 46;
    /// `msync(addr, len, flags)`.
    pub const MSYNC: u64 = 227;
    /// `fallocate(fd, mode, offset, len)`, answered `EOPNOTSUPP` for an open descriptor.
    pub const FALLOCATE: u64 = 47;
    /// `fchmod`.
    pub const FCHMOD: u64 = 52;
    /// `fchmodat`.
    pub const FCHMODAT: u64 = 53;
    /// `pread64`.
    pub const PREAD64: u64 = 67;
    /// `pwrite64`.
    pub const PWRITE64: u64 = 68;
    /// `preadv(fd, iov, iovcnt, offset)`.
    pub const PREADV: u64 = 69;
    /// `pwritev(fd, iov, iovcnt, offset)`.
    pub const PWRITEV: u64 = 70;
    /// `readlinkat`.
    pub const READLINKAT: u64 = 78;
    /// `fsync`.
    pub const FSYNC: u64 = 82;
    /// `fdatasync`.
    pub const FDATASYNC: u64 = 83;
    /// `utimensat`.
    pub const UTIMENSAT: u64 = 88;
    /// `renameat2`.
    pub const RENAMEAT2: u64 = 276;
    /// `close`.
    pub const CLOSE: u64 = 57;
    /// `close_range(first, last, flags)`.
    pub const CLOSE_RANGE: u64 = 436;
    /// `getdents64`.
    pub const GETDENTS64: u64 = 61;
    /// `lseek`.
    pub const LSEEK: u64 = 62;
    /// `read`.
    pub const READ: u64 = 63;
    /// `write`.
    pub const WRITE: u64 = 64;
    /// `openat`.
    pub const OPENAT: u64 = 56;
    /// `newfstatat`.
    pub const NEWFSTATAT: u64 = 79;
    /// `fstat`.
    pub const FSTAT: u64 = 80;
    /// `exit_group`.
    pub const EXIT_GROUP: u64 = 94;
    /// `munmap`.
    pub const MUNMAP: u64 = 215;
    /// `mremap(old_address, old_size, new_size, flags, new_address)`.
    pub const MREMAP: u64 = 216;
    /// `brk`.
    pub const BRK: u64 = 214;
    /// `mmap`.
    pub const MMAP: u64 = 222;
    /// `mprotect`.
    pub const MPROTECT: u64 = 226;
    /// `mincore`.
    pub const MINCORE: u64 = 232;
    /// `madvise`.
    pub const MADVISE: u64 = 233;
    /// `faccessat(dirfd, path, mode)`.
    pub const FACCESSAT: u64 = 48;
    /// `faccessat2(dirfd, path, mode, flags)`.
    pub const FACCESSAT2: u64 = 439;
    /// `ioctl(fd, request, arg)`.
    pub const IOCTL: u64 = 29;
    /// `set_tid_address(tidptr)`.
    pub const SET_TID_ADDRESS: u64 = 96;
    /// `set_robust_list(head, len)`.
    pub const SET_ROBUST_LIST: u64 = 99;
    /// `unshare(flags)`.
    pub const UNSHARE: u64 = 97;
    /// `sched_getaffinity(pid, len, mask)`.
    pub const SCHED_GETAFFINITY: u64 = 123;
    /// `sigaltstack(ss, old_ss)`.
    pub const SIGALTSTACK: u64 = 132;
    /// `setpgid(pid, pgid)`.
    pub const SETPGID: u64 = 154;
    /// `getpgid(pid)`.
    pub const GETPGID: u64 = 155;
    /// `getsid(pid)`.
    pub const GETSID: u64 = 156;
    /// `setsid()`.
    pub const SETSID: u64 = 157;
    /// `getresuid(ruid, euid, suid)`.
    pub const GETRESUID: u64 = 148;
    /// `getresgid(rgid, egid, sgid)`.
    pub const GETRESGID: u64 = 150;
    /// `sysinfo(info)`.
    pub const SYSINFO: u64 = 179;
    /// `execve(path, argv, envp)`.
    pub const EXECVE: u64 = 221;
    /// `execveat(dirfd, path, argv, envp, flags)`.
    pub const EXECVEAT: u64 = 281;
    /// `kill(pid, sig)`.
    pub const KILL: u64 = 129;
    /// `tkill(tid, sig)`.
    pub const TKILL: u64 = 130;
    /// `tgkill(tgid, tid, sig)`.
    pub const TGKILL: u64 = 131;
    /// `rt_sigpending(set, sigsetsize)`.
    pub const RT_SIGPENDING: u64 = 136;
    /// `rt_sigtimedwait(set, info, timeout, sigsetsize)`.
    pub const RT_SIGTIMEDWAIT: u64 = 137;
    /// `rt_sigsuspend(mask, sigsetsize)`.
    pub const RT_SIGSUSPEND: u64 = 133;
    /// `rt_sigreturn()`.
    pub const RT_SIGRETURN: u64 = 139;
    /// `rt_sigaction(sig, act, oact, sigsetsize)`.
    pub const RT_SIGACTION: u64 = 134;
    /// `rt_sigprocmask(how, set, oset, sigsetsize)`.
    pub const RT_SIGPROCMASK: u64 = 135;
    /// `uname(buf)`.
    pub const UNAME: u64 = 160;
    /// `sethostname(name, len)`.
    pub const SETHOSTNAME: u64 = 161;
    /// `setdomainname(name, len)`.
    pub const SETDOMAINNAME: u64 = 162;
    /// `getpid()`.
    pub const GETPID: u64 = 172;
    /// `getppid()`.
    pub const GETPPID: u64 = 173;
    /// `getuid()`.
    pub const GETUID: u64 = 174;
    /// `geteuid()`.
    pub const GETEUID: u64 = 175;
    /// `getgid()`.
    pub const GETGID: u64 = 176;
    /// `getegid()`.
    pub const GETEGID: u64 = 177;
    /// `getgroups(size, list)`.
    pub const GETGROUPS: u64 = 158;
    /// `gettid()`.
    pub const GETTID: u64 = 178;
    /// `prlimit64(pid, resource, new, old)`.
    pub const PRLIMIT64: u64 = 261;
    /// `getrandom(buf, len, flags)`: answered by the host, which has a source of random bytes.
    pub const GETRANDOM: u64 = 278;
    /// `rseq(rseq, len, flags, sig)`.
    pub const RSEQ: u64 = 293;
    /// `readv(fd, iov, iovcnt)`: answered as a `read` into the first buffer that is not empty.
    pub const READV: u64 = 65;
    /// `preadv2(fd, iov, iovcnt, offset, offset_high, flags)`: answered as `readv` at an offset.
    pub const PREADV2: u64 = 286;
    /// `pwritev2(fd, iov, iovcnt, offset, offset_high, flags)`: answered as `writev` or `pwritev`.
    pub const PWRITEV2: u64 = 287;
    /// `writev(fd, iov, iovcnt)`: to a standard output stream, answered by the host.
    pub const WRITEV: u64 = 66;
    /// `exit(status)`: the one thread's end, which is the process's.
    pub const EXIT: u64 = 93;
    /// `prctl(option, arg2, arg3, arg4, arg5)`.
    pub const PRCTL: u64 = 167;
    /// `statfs(path, buf)`.
    pub const STATFS: u64 = 43;
    /// `fstatfs(fd, buf)`.
    pub const FSTATFS: u64 = 44;
    /// `getitimer(which, value)`.
    pub const GETITIMER: u64 = 102;
    /// `setitimer(which, new, old)`.
    pub const SETITIMER: u64 = 103;
    /// `timer_create(clock, sevp, timerid)`.
    pub const TIMER_CREATE: u64 = 107;
    /// `timer_gettime(timerid, value)`.
    pub const TIMER_GETTIME: u64 = 108;
    /// `timer_getoverrun(timerid)`.
    pub const TIMER_GETOVERRUN: u64 = 109;
    /// `timer_settime(timerid, flags, new, old)`.
    pub const TIMER_SETTIME: u64 = 110;
    /// `timer_delete(timerid)`.
    pub const TIMER_DELETE: u64 = 111;
    /// `clock_gettime(clock, tp)`.
    pub const CLOCK_GETTIME: u64 = 113;
    /// `clock_getres(clock, res)`.
    pub const CLOCK_GETRES: u64 = 114;
    /// `gettimeofday(tv, tz)`.
    pub const GETTIMEOFDAY: u64 = 169;
    /// `setxattr`, `lsetxattr` and `fsetxattr`: 5, 6 and 7.
    pub const SETXATTR: u64 = 5;
    /// `lsetxattr(path, name, value, size, flags)`.
    pub const LSETXATTR: u64 = 6;
    /// `fsetxattr(fd, name, value, size, flags)`.
    pub const FSETXATTR: u64 = 7;
    /// `getxattr(path, name, value, size)`.
    pub const GETXATTR: u64 = 8;
    /// `lgetxattr(path, name, value, size)`.
    pub const LGETXATTR: u64 = 9;
    /// `fgetxattr(fd, name, value, size)`.
    pub const FGETXATTR: u64 = 10;
    /// `listxattr(path, list, size)`.
    pub const LISTXATTR: u64 = 11;
    /// `llistxattr(path, list, size)`.
    pub const LLISTXATTR: u64 = 12;
    /// `flistxattr(fd, list, size)`.
    pub const FLISTXATTR: u64 = 13;
    /// `removexattr(path, name)`.
    pub const REMOVEXATTR: u64 = 14;
    /// `lremovexattr(path, name)`.
    pub const LREMOVEXATTR: u64 = 15;
    /// `fremovexattr(fd, name)`.
    pub const FREMOVEXATTR: u64 = 16;
    /// `socket(domain, type, protocol)`.
    pub const SOCKET: u64 = 198;
    /// `socketpair(domain, type, protocol, sv)`.
    pub const SOCKETPAIR: u64 = 199;
    /// Bind a local stream to a path.
    pub const BIND: u64 = 200;
    /// Set the pending connection limit.
    pub const LISTEN: u64 = 201;
    /// Accept the next pending stream.
    pub const ACCEPT: u64 = 202;
    /// Accept with descriptor and status flags.
    pub const ACCEPT4: u64 = 242;
    /// `connect(fd, addr, len)`.
    pub const CONNECT: u64 = 203;
    /// `setsockopt(fd, level, name, value, len)`.
    pub const SETSOCKOPT: u64 = 208;
    /// `getsockname(fd, addr, len)`.
    pub const GETSOCKNAME: u64 = 204;
    /// `getpeername(fd, addr, len)`.
    pub const GETPEERNAME: u64 = 205;
    /// `sendto(fd, buf, len, flags, addr, addrlen)`.
    pub const SENDTO: u64 = 206;
    /// `recvfrom(fd, buf, len, flags, addr, addrlen)`.
    pub const RECVFROM: u64 = 207;
    /// `sendmsg(fd, msg, flags)`.
    pub const SENDMSG: u64 = 211;
    /// `recvmsg(fd, msg, flags)`.
    pub const RECVMSG: u64 = 212;
    /// `fadvise64(fd, offset, len, advice)`.
    pub const FADVISE64: u64 = 223;
    /// `statx(dirfd, path, flags, mask, buf)`.
    pub const STATX: u64 = 291;
    /// `fcntl(fd, cmd, arg)`.
    pub const FCNTL: u64 = 25;
    /// `dup(fd)`.
    pub const DUP: u64 = 23;
    /// `dup3(old, new, flags)`, which the C library's `dup2` calls.
    pub const DUP3: u64 = 24;
    /// `pipe2(fds, flags)`.
    pub const PIPE2: u64 = 59;
    /// `wait4(pid, status, options, rusage)`.
    pub const WAIT4: u64 = 260;
    /// `waitid(which, upid, infop, options, rusage)`.
    pub const WAITID: u64 = 95;
    /// `flock(fd, operation)`.
    pub const FLOCK: u64 = 32;
}

/// Linux error numbers, returned negated.
pub mod errno {
    /// Operation not permitted.
    pub const EPERM: i64 = 1;
    /// No such file or directory.
    pub const ENOENT: i64 = 2;
    /// No such device or address: opening a socket node.
    pub const ENXIO: i64 = 6;
    /// Argument list too long.
    pub const E2BIG: i64 = 7;
    /// Not a format the loader runs.
    pub const ENOEXEC: i64 = 8;
    /// Input/output error: the image is damaged in a way a lookup found.
    pub const EIO: i64 = 5;
    /// Bad file descriptor.
    pub const EBADF: i64 = 9;
    /// Out of memory: the arena has no room for the request.
    pub const ENOMEM: i64 = 12;
    /// No such device: a mapping of a file, which the sentry does not make yet.
    pub const ENODEV: i64 = 19;
    /// Permission denied.
    pub const EACCES: i64 = 13;
    /// Device or resource busy: the root cannot be removed.
    pub const EBUSY: i64 = 16;
    /// File exists.
    pub const EEXIST: i64 = 17;
    /// Cross-device link: a folder the layer does not rename, which a program copies instead.
    pub const EXDEV: i64 = 18;
    /// No space left on device: the layer is full.
    pub const ENOSPC: i64 = 28;
    /// Directory not empty.
    pub const ENOTEMPTY: i64 = 39;
    /// Bad address: the pointer is outside the guest's memory.
    pub const EFAULT: i64 = 14;
    /// Not a directory.
    pub const ENOTDIR: i64 = 20;
    /// Is a directory.
    pub const EISDIR: i64 = 21;
    /// Invalid argument.
    pub const EINVAL: i64 = 22;
    /// Too many open files.
    pub const EMFILE: i64 = 24;
    /// Illegal seek.
    pub const ESPIPE: i64 = 29;
    /// Read-only file system: the zone is sealed.
    pub const EROFS: i64 = 30;
    /// File name too long.
    pub const ENAMETOOLONG: i64 = 36;
    /// Too many levels of symbolic links.
    pub const ELOOP: i64 = 40;
    /// Function not implemented: a request the sentry does not carry out.
    pub const ENOSYS: i64 = 38;
    /// Not a socket.
    pub const ENOTSOCK: i64 = 88;
    /// A socket is connected: `sendto` named a destination.
    pub const EISCONN: i64 = 106;
    /// No protocol of that number.
    pub const EPROTONOSUPPORT: i64 = 93;
    /// No socket of that type.
    pub const ESOCKTNOSUPPORT: i64 = 94;
    /// No address family of that number.
    pub const EAFNOSUPPORT: i64 = 97;
    /// Bad descriptor for the directory: the folder is not one the descriptor names.
    pub const EBADFD: i64 = 77;
    /// Try again: no thread slot is free, or a futex's word has already changed.
    pub const EAGAIN: i64 = 11;
    /// The time given ran out.
    pub const ETIMEDOUT: i64 = 110;
    /// No such process.
    pub const ESRCH: i64 = 3;
    /// A signal cut the call short.
    pub const EINTR: i64 = 4;
    /// No data: the attribute asked for is not there.
    pub const ENODATA: i64 = 61;
    /// The operation is not supported on this file system.
    pub const ENOTSUP: i64 = 95;
    /// The result is too large for the buffer.
    pub const ERANGE: i64 = 34;
}

/// `openat` flags, from Linux's `fcntl.h`.
pub(crate) mod flags {
    pub const ACCMODE: u64 = 3;
    pub const CREAT: u64 = 0o100;
    pub const TRUNC: u64 = 0o1000;
    pub const APPEND: u64 = 0o2000;
    /// `O_DIRECTORY` on aarch64 (`asm/fcntl.h`, differs from x86_64's `0o200000`).
    pub const DIRECTORY: u64 = 0o40000;
    /// `AT_FDCWD`, as the program passes it: -100 as a 64-bit value.
    pub const AT_FDCWD: u64 = (-100i64) as u64;
    /// `AT_SYMLINK_NOFOLLOW` for `newfstatat`.
    pub const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
    /// `AT_SYMLINK_FOLLOW` for `linkat`.
    pub const AT_SYMLINK_FOLLOW: u64 = 0x400;
    /// `AT_EMPTY_PATH`: an empty path names the descriptor itself, as glibc's `fstat` passes it.
    pub const AT_EMPTY_PATH: u64 = 0x1000;
    pub const SEEK_SET: u64 = 0;
    pub const SEEK_CUR: u64 = 1;
    pub const SEEK_END: u64 = 2;
}

/// The calls whose first argument is a C `int`: a descriptor, `AT_FDCWD` or a process ID, which the
/// kernel truncates to 32 bits and sign-extends. One bit for each call number, so a call pays a
/// shift and a test.
const INT_FIRST: [u64; 7] = bits(&[
    nr::PSELECT6,
    nr::CLOSE,
    nr::PREADV2,
    nr::PWRITEV2,
    nr::READ,
    nr::WRITE,
    nr::WRITEV,
    nr::PREAD64,
    nr::PREADV,
    nr::PWRITE64,
    nr::PWRITEV,
    nr::LSEEK,
    nr::FSTAT,
    nr::GETDENTS64,
    nr::FCNTL,
    nr::IOCTL,
    nr::FTRUNCATE,
    nr::FCHMOD,
    nr::FCHOWN,
    nr::FLOCK,
    nr::FSYNC,
    nr::FDATASYNC,
    nr::FSTATFS,
    nr::FADVISE64,
    nr::FCHDIR,
    nr::RECVFROM,
    nr::SENDTO,
    nr::RECVMSG,
    nr::SENDMSG,
    nr::BIND,
    nr::LISTEN,
    nr::ACCEPT,
    nr::ACCEPT4,
    nr::CONNECT,
    nr::GETSOCKNAME,
    nr::GETPEERNAME,
    nr::GETSOCKOPT,
    nr::SHUTDOWN,
    nr::DUP,
    nr::DUP3,
    nr::OPENAT,
    nr::MKNODAT,
    nr::MKDIRAT,
    nr::UNLINKAT,
    nr::FACCESSAT,
    nr::FACCESSAT2,
    nr::NEWFSTATAT,
    nr::READLINKAT,
    nr::STATX,
    nr::FCHMODAT,
    nr::FCHOWNAT,
    nr::UTIMENSAT,
    nr::EXECVEAT,
    nr::WAIT4,
    nr::WAITID,
    nr::KILL,
    nr::TKILL,
    nr::TGKILL,
    nr::LINKAT,
    nr::RENAMEAT,
    nr::RENAMEAT2,
    nr::EPOLL_CTL,
    nr::EPOLL_PWAIT,
    nr::EPOLL_PWAIT2,
    nr::SETPGID,
    nr::GETPGID,
    nr::GETSID,
]);

/// The calls with another argument that is an `int`, besides the first: `dup3`, `tgkill` and
/// `setpgid` the second, `linkat`, the renames and `epoll_ctl` the third, `symlinkat` its second
/// only.
const INT_OTHER: [u64; 7] = bits(&[
    nr::SETPGID,
    nr::EPOLL_CTL,
    nr::DUP3,
    nr::TGKILL,
    nr::LINKAT,
    nr::RENAMEAT,
    nr::RENAMEAT2,
    nr::SYMLINKAT,
]);

/// The flags of `preadv2` that only hint at how a read is done: `RWF_HIPRI`, `DSYNC`, `SYNC`,
/// `NOWAIT` and `APPEND`.
pub(crate) const RWF_READ_HINTS: u64 = 0x1f;
/// The flags of `pwritev2` that only hint at how a write is done: `RWF_HIPRI`, `DSYNC`, `SYNC`,
/// and `NOWAIT` (`RWF_APPEND` changes write semantics and is refused with `ENOTSUP`).
pub(crate) const RWF_WRITE_HINTS: u64 = 0x0f;

/// A set of call numbers, one bit each.
const fn bits(list: &[u64]) -> [u64; 7] {
    let mut set = [0u64; 7];
    let mut i = 0;
    while i < list.len() {
        set[(list[i] >> 6) as usize] |= 1 << (list[i] & 63);
        i += 1;
    }
    set
}

/// Whether `nr` is in `set`.
#[inline(always)]
fn has(set: &[u64; 7], nr: u64) -> bool {
    nr < 448 && set[(nr >> 6) as usize] >> (nr & 63) & 1 != 0
}

/// Sign-extends the low 32 bits of each argument of `nr` that is an `int`.
#[inline(always)]
pub(crate) fn truncate_int_args(nr: u64, args: &mut [u64; 6]) {
    let int = |a: u64| a as i32 as i64 as u64;
    if has(&INT_FIRST, nr) {
        args[0] = int(args[0]);
    }
    if has(&INT_OTHER, nr) {
        match nr {
            nr::DUP3 | nr::TGKILL | nr::SETPGID => args[1] = int(args[1]),
            nr::SYMLINKAT => args[1] = int(args[1]),
            _ => args[2] = int(args[2]),
        }
    }
}
