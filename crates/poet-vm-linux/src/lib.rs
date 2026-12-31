//! The file calls of poet-vm's sentry, answered from a carboy image, with no hypervisor.
//!
//! The sentry runs in the guest, at the guest's kernel privilege, and this crate is its logic:
//! given a system call, it answers from the image or from its own state, or says that the call
//! must go to the host. It is `no_std` and allocates nothing, so the same code runs in the guest
//! (`poet-vm-sentry`) and in the tests on every system, with a fake guest memory
//! (`poet-vm-testkit`).
//!
//! The calls answered here: `openat`, `close`, `read`, `pread64`, `lseek`, `getdents64`, `fstat`,
//! `newfstatat` and `readlinkat`. A world with a layer (the `layer` module) also
//! answers the writes: `write` and `pwrite64` to a file, `ftruncate`, `mkdirat`, `unlinkat`,
//! `renameat`, `renameat2`, `symlinkat`, `fchmod`, `fchmodat`, `utimensat`, `fsync` and
//! `fdatasync`; a world without one answers them with `EROFS`. The calls a C library makes at start
//! are answered too: the process calls (`process` module: ids, limits, `uname`, the
//! signal set-up, `prctl`, the clocks, `getcwd`), the timers (`timer` module: `setitimer`,
//! `getitimer` and the POSIX timers `timer_create` to `timer_delete`), the devices under `/dev` (`device` module),
//! `faccessat`, `statx`, `statfs`, `fcntl`, `fadvise64` and the xattr calls; `flock` and
//! `fcntl`'s locks keep processes apart (the `lock` module); `/proc/stat` and
//! `/proc/cpuinfo` are made from the world's machine (the `procfs` module); inotify watches
//! entries and hears the layer's changes (the `inotify` module). Descriptors
//! name open-file descriptions, which `dup`, `dup3` and `fcntl` share, and `pipe2` makes pipes
//! (the `fd` and `pipe` modules). A `write` or `writev` to a standard output stream,
//! `getrandom` and `exit_group` (and the last thread's `exit`) are forwarded to the host. The threads (the `thread` module) are decided here, and
//! what blocks or starts a vCPU is a step the host carries out: `clone` of a thread, `exit` of
//! one, the futex, `nanosleep` and `clock_nanosleep`. Any other call is forwarded too, and the host refuses
//! the run with its number: nothing answers it with a guess.
//!
//! # Start here
//!
//! ```
//! # use poet_vm_linux::{Processes, Sentry, Step, Memory};
//! # fn demo(image: poet_vm_image::Image<'_>, mem: impl Memory, reads: poet_vm_image::ReadSet<'_>) {
//! let mut table = Box::new(Processes::NEW);
//! let mut sentry = Sentry::new(image, mem, reads, &mut table);
//! match sentry.syscall(56 /* openat */, [u64::MAX - 99, 0, 0, 0, 0, 0]) {
//!     Step::Return(value) => { let _ = value; }
//!     Step::Forward { nr, args } => { let _ = (nr, args); }
//!     Step::Spill { first, count } => { let _ = (first, count); }
//!     // A thread to start, a wait or a sleep, which the host carries out.
//!     other => { let _ = other; }
//! }
//! # }
//! ```

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

use poet_vm_image::{Access, Entry, Image, Kind, Last, Number, ReadSet, Stop};

pub mod caps;
pub mod counts;
mod cwd;
mod device;
pub mod elf;
mod event;
mod exec;
mod fd;
mod filemap;
mod group;
pub mod heap;
pub mod inotify;
pub mod layer;
pub mod link;
mod lock;
mod pipe;
pub mod pool;
mod proc;
mod process;
mod procfs;
mod pty;
pub mod read_only;
mod selfinfo;
mod shared;
pub mod signal;
mod socket;
pub mod terminal;
pub mod thread;
mod timer;
mod unix;
use core::sync::atomic::{AtomicU64, Ordering};
pub use device::Device;
pub use event::{EPOLL_ENTRIES, EPOLL_SETS, EVENTFDS};
pub use exec::{ExecStart, SCRIPT_REWRITES, script};
pub use heap::Heap;
pub use inotify::{INOTIFY_AREA, INOTIFY_INSTANCES, INOTIFY_QUEUE, INOTIFY_WATCHES};
use layer::Flow;
pub use layer::{LayerZone, MAX_WRITE, layer_errno};
pub use lock::{LOCK_WORD, LOCKS};
pub use pipe::{PIPE_BUF, PIPE_SIZE, PIPES, PIPES_PER_BLOCK};
pub use pool::{Pool, Release, Taken};
pub use proc::{MAX_PROCS, Processes, WAIT_WORDS};
pub use process::PID;
pub use signal::{Delivery, Regs};
pub use thread::{MAX_THREADS, NewThread, ThreadExit, Wait, Wake};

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
mod flags {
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

/// The longest path a program may pass, with its NUL (Linux's `PATH_MAX`).
pub const PATH_MAX: usize = 4096;
/// Descriptors a program may hold open at once, and the open-file descriptions a world may have
/// open, Linux's default soft limit. A multiple of 64, for the bit sets of
/// descriptors.
pub const FDS: usize = 1024;

/// The most bytes of the world's input one `read` of standard input asks the host for: a
/// read asks for at most this, so the host copies a bounded answer.
pub const INPUT_READ: u64 = 64 << 10;
/// The size of `struct stat` on aarch64.
pub const STAT_SIZE: usize = 128;

/// The guest's memory as the sentry sees it. An implementation gives `None` for a range that is
/// not mapped, and refuses a write into the image.
pub trait Memory {
    /// Prefer whole-block alignment for large private mappings when space allows.
    fn align_large_mappings(&self) -> bool {
        false
    }

    /// The bytes at `addr`, `len` long, if they are readable.
    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]>;
    /// The bytes at `addr`, `len` long, if they are writable.
    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]>;
    /// Zeroes the bytes at `addr`, `len` long, if they are writable. An implementation may use a
    /// faster way than writing each byte; the default writes them.
    fn zero(&mut self, addr: u64, len: usize) -> Option<()> {
        self.bytes_mut(addr, len)?.fill(0);
        Some(())
    }
    /// The guest address of `bytes`, when they are bytes of the image: a mapping of an image
    /// file points there. The default knows no image, so every mapping is a copy.
    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        let _ = bytes;
        None
    }
    /// The image's guest range, start and end, if the memory has one.
    fn image_span(&self) -> Option<(u64, u64)> {
        None
    }
    /// Asks the host a link call ([`link::op`]) with its arguments, and gives its answer: a
    /// value, or a negative errno. The default has no host, so every call is `ENOSYS`.
    fn host_link(&self, op: u64, args: [u64; 5]) -> i64 {
        let _ = (op, args);
        -38
    }
    /// Whether the world has a boundary port of its caller's, so a `socket` makes a link. The
    /// default has none.
    fn boundary_open(&self) -> bool {
        false
    }
    /// Names the image's pages from `image_addr`, `len` bytes of whole pages, at the program's
    /// `addr`, which the heap has just handed out zeroed: the program reads the image's bytes
    /// there, and its first write to a page copies that page. `None` when the memory
    /// cannot name them, and nothing is changed: the caller copies the bytes. The default names
    /// none.
    fn map_image(&mut self, addr: u64, image_addr: u64, len: u64) -> Option<()> {
        let _ = (addr, image_addr, len);
        None
    }
    /// The whole 2 MiB blocks at `[addr, addr + len)` are not needed: nothing maps them, or the
    /// program said so with `madvise`. They read as zero when next touched, and the memory may
    /// take back what backs them. The default zeroes them.
    fn release(&mut self, addr: u64, len: u64) {
        let _ = self.zero(addr, len as usize);
    }
    /// Applies Linux `PROT_*` bits (`prot_bits`) to the page-aligned range `[addr, addr + len)`
    /// in hardware page tables. Returns `None` if page table allocation fails. The default does
    /// nothing.
    fn protect(&mut self, addr: u64, len: u64, prot_bits: u64) -> Option<()> {
        let _ = (addr, len, prot_bits);
        Some(())
    }
    /// Invalidates page-table entries for `[addr, addr + len)` after `munmap` or `mremap` when
    /// surrounding pages keep the containing 2 MiB block alive. The default does nothing.
    fn unmap(&mut self, addr: u64, len: u64) {
        let _ = (addr, len);
    }
    /// The sentry wrote code at `[addr, addr + len)` with data stores, such as an `execve`'s
    /// segments: the instruction cache must not run what was there before. The default,
    /// for memory no processor runs, does nothing.
    fn sync_code(&mut self, addr: u64, len: usize) {
        let _ = (addr, len);
    }
    /// The memory the program may use, and how much of it is free, in bytes, for `sysinfo`. The
    /// default knows none.
    fn measure_ram(&self) -> Option<Ram> {
        None
    }
    /// The next block of memory to give back to the host at counter `now`, if one is due
    /// The default holds no blocks.
    fn release_due(&mut self, now: u64) -> Option<Release> {
        let _ = now;
        None
    }
    /// Backs the buffer of pipe `pipe`, below [`PIPES`], of [`PIPE_SIZE`] bytes in memory the
    /// program cannot reach, with the others of its 2 MiB block
    /// ([`PIPES_PER_BLOCK`]); a buffer backed before stays so. `false` when the memory
    /// has none to give, and `pipe2` is `ENOMEM`. The default has none.
    fn back_pipe(&mut self, pipe: usize) -> bool {
        let _ = pipe;
        false
    }
    /// Copies `len` bytes between the program's memory at `addr` and the buffer of pipe `pipe`
    /// at `at`, into the pipe when `into_pipe`, out of it otherwise; `at + len` is at most
    /// [`PIPE_SIZE`]. `None` when the program's range is not its memory.
    fn pipe_copy(
        &mut self,
        pipe: usize,
        at: usize,
        addr: u64,
        len: usize,
        into_pipe: bool,
    ) -> Option<()> {
        let _ = (pipe, at, addr, len, into_pipe);
        None
    }
    /// Sets wait word `word`, below [`WAIT_WORDS`], to `value`: a pipe's change counter,
    /// then a process's, in a word the host reads for a wait and the
    /// program cannot write. Gives the word's address.
    fn set_wait_word(&mut self, word: usize, value: u32) -> u64 {
        let _ = (word, value);
        0
    }
    /// Backs the block `execve` stages its arguments in, [`heap::BLOCK`] bytes, and gives its
    /// address, which every address space reaches. The default stages in `gap`, a free
    /// block of the running space.
    fn back_stage(&mut self, gap: u64) -> Option<u64> {
        self.bytes_mut(gap, heap::BLOCK as usize)?;
        Some(gap)
    }
    /// Gives back the staging block at `at`.
    fn release_stage(&mut self, at: u64) {
        self.release(at, heap::BLOCK);
    }
    /// Address of a read-only, EL0-executable `rt_sigreturn` trampoline (`mov x8, #139; svc #0`),
    /// when the platform provides one outside the guest's NX stack. `None` falls back to placing
    /// the trampoline on the signal frame (used by unit-test memory rigs).
    fn sigreturn_trampoline(&self) -> Option<u64> {
        None
    }
    /// Makes an address space for a process, with the mappings every space shares,
    /// and gives the memory's name for it; `None` when no table or name is left. The default has
    /// one space only.
    fn new_space(&mut self) -> Option<u32> {
        None
    }
    /// The records of the program's memory in each address space, [`MAX_PROCS`] of them or more,
    /// one for each space the sentry does not run at the moment. Asked for
    /// when a process first needs a space of its own, and each time the sentry moves between
    /// spaces, so an implementation may make room for them at the first ask. `None`: a world has
    /// one address space, and a `fork`, or an `execve` that needs a new space, is `ENOMEM`. The
    /// default has none.
    fn space_records(&mut self) -> Option<&mut [Heap]> {
        None
    }
    /// The bytes of inotify's watches and queues, [`INOTIFY_AREA`] of them, in memory the program
    /// cannot reach. Asked for at each inotify call, so an implementation may make
    /// room for them at the first ask; every byte pattern is valid and the first ask finds
    /// zeroes. `None`: `inotify_init1` is `ENOMEM`. The default has none.
    fn watch_area(&mut self) -> Option<&mut [u8]> {
        None
    }
    /// Makes an address space for a `fork`: a copy of the one the calling processor
    /// runs, as it is now, sharing every block with it until either writes one, and gives the
    /// memory's name for it. `None` when no table or name is left, and nothing changed. The
    /// default has one space only.
    fn fork_space(&mut self) -> Option<u32> {
        None
    }
    /// Accept a child-only ID write in a newly forked space. A platform returning
    /// true must finish it before starting the child, or discard it on startup
    /// failure. The default writes synchronously via `bytes_mut`.
    fn defer_child_tid(&mut self, _addr: u64, _tid: u32) -> bool {
        false
    }

    /// The calling processor runs space `id` from now on.
    fn enter_space(&mut self, id: u32) {
        let _ = id;
    }
    /// Gives back the tables of space `id`, which no processor runs and whose blocks were
    /// released.
    fn drop_space(&mut self, id: u32) {
        let _ = id;
    }
}

/// The memory a world may use, as `sysinfo` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ram {
    /// Every byte the program's memory may take.
    pub total: u64,
    /// The bytes not in use.
    pub free: u64,
}

/// What the sentry does with one system call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Give this value back to the program, in `x0`.
    Return(i64),
    /// The host must answer this call: its number and arguments.
    Forward {
        /// The system call number.
        nr: u64,
        /// The six arguments, `x0` to `x5`.
        args: [u64; 6],
    },
    /// The layer asks the host to spill these data pages to its file. Nothing changed:
    /// once the host has spilled them, the caller makes the same call again.
    Spill {
        /// The first data page.
        first: u32,
        /// How many.
        count: u32,
    },
    /// Start a thread on a vCPU of its own. The caller answers the parent with the
    /// thread's ID, or, when the host cannot start it, calls [`Sentry::thread_failed`] and
    /// answers `-EAGAIN`.
    Start(NewThread),
    /// Wait on the host, as [`Step::Block`] does, also until a link of `read` is readable or one
    /// of `write` is writable (each a bit of a link's number); then the same call is asked again.
    BlockLinks {
        /// The wait on the poll word.
        wait: Wait,
        /// The links to wait to read.
        read: u64,
        /// The links to wait to write.
        write: u64,
    },
    /// Wait on a futex on the host, after letting go of the sentry. The answer is 0
    /// when woken, `-EAGAIN` when the word had changed, `-ETIMEDOUT` when the time ran out.
    Wait(Wait),
    /// Wake futex waiters on the host. The answer is the number woken.
    Wake(Wake),
    /// Sleep on the host for this many nanoseconds, then answer 0.
    Sleep(u64),
    /// End this thread, which is not the last: the caller ends its vCPU.
    ExitThread(ThreadExit),
    /// `execve` replaced the program: the caller asks the host for the 16 random bytes,
    /// clears every register and resumes at the new entry.
    Exec(ExecStart),
    /// `execve` gave up the old program and could not load the new one: the caller ends the world,
    /// as Linux kills the process.
    ExecFailed,
    /// The call must wait for a change of a pipe, of a process's children
    /// or of any pipe, for a `poll`: the caller lets go of the sentry, waits on the
    /// host as for a futex, for the time the wait gives if it does, then makes the same call
    /// again.
    Block(Wait),
    /// The calling process, which is not PID 1, ended: the caller stops the threads in
    /// `stop`, then ends its own vCPU.
    ExitProcess(ProcessExit),
    /// A signal ended other processes: the caller stops the threads in this set, a bit
    /// each, frees their slots with [`Sentry::free_slots`], and answers 0.
    Stop(u64),
}

/// The end of a process that is not PID 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExit {
    /// Its status.
    pub status: i32,
    /// The thread slots of its other threads, a bit each, which the caller stops.
    pub stop: u64,
}

/// An open descriptor. Small and `Copy`, so opening and closing one moves a few words. A file
/// is named by its entry's number, and a read looks its bytes up in the image, so a
/// slot borrows nothing. The first kind is a file, so a slot of zeroes is valid.
#[derive(Clone, Copy)]
#[repr(u8)]
enum Slot {
    File {
        number: Number,
        offset: u64,
    },
    Folder {
        number: Number,
        /// 0 for `.`, 1 for `..`, 2 and on for the children, in the order the image lists them.
        position: u64,
    },
    /// A file or folder of a world with a layer, named by its path. The path is in the
    /// layer zone's pool, at the descriptor's place, `path` bytes long.
    Node {
        /// The length of the path in the pool, or `PATH_UNKNOWN` for one opened while the layer
        /// had no change: its path is then the image entry's, worked out when it is needed.
        path: u16,
        /// The entry's number: the image's for an image entry.
        number: Number,
        folder: bool,
        read: bool,
        write: bool,
        append: bool,
        /// Whether the file is the image's, whose bytes are read while the layer has had no
        /// change.
        image: bool,
        /// A file's offset, or a folder's position as in `Folder`.
        offset: u64,
    },
    /// A device the program opened by name.
    Device {
        device: Device,
        write: bool,
    },
    /// A file of `/proc` the sentry makes, and the offset of the next read.
    Proc {
        /// Which file.
        file: procfs::ProcFile,
        /// Where the next read starts.
        offset: u64,
    },
    /// A standard stream: 0 the input, 1 the output, 2 the error output.
    Stream(u8),
    /// An end of a pipe.
    Pipe {
        /// The pipe's index.
        pipe: u16,
        /// Whether it reads the pipe: a read end, or a FIFO opened `O_RDWR`.
        read: bool,
        /// Whether it writes the pipe: a write end, or a FIFO opened `O_RDWR`.
        write: bool,
    },
    /// One end of a pair of connected sockets, which is two pipes, one for each direction.
    Socket {
        /// Local address record, absent for socketpair.
        local: Option<u8>,
        /// The pipe this end reads.
        rx: u16,
        /// The pipe this end writes.
        tx: u16,
        /// What `shutdown` closed of it: its reading side, its writing side, a bit each.
        shut: u8,
    },
    /// An event counter, by its index.
    Event(u8),
    /// An epoll set, by its index.
    Epoll(u8),
    /// An inotify instance, by its index.
    Inotify(u8),
    /// A host link (ADR nz4h) or a local stream before connection (ADR em46).
    Link {
        /// The link's number, below [`link::LINKS`].
        id: u8,
        /// Its address family, as the program made it.
        domain: u8,
        /// Whether `connect` succeeded.
        connected: bool,
        /// What `shutdown` closed of it: its reading side, its writing side, a bit each.
        shut: u8,
    },
    /// One end of a guest pseudo-terminal pair (`/dev/ptmx` or `/dev/pts/N`).
    Pty {
        /// Index into the PTY table (`0..pty::MAX_PTYS`, exposed as `/dev/pts/<pty+1>`).
        pty: u8,
        /// `true` for the master end, `false` for the slave end.
        master: bool,
    },
}

/// The sentry's state for one world: the image, the descriptors and the read set.
pub struct Sentry<'a, M: Memory> {
    image: Image<'a>,
    mem: M,
    reads: ReadSet<'a>,
    /// The processes and their address spaces. Each process's descriptors and
    /// close-on-exec marks are in its record.
    procs: proc::Procs<'a>,
    /// The open-file descriptions, in the table apart from the sentry.
    descs: &'a mut [fd::Desc; FDS],
    /// The image file last opened or read, and its bytes: a slot names a file by its number, and
    /// a read of the same file looks nothing up.
    file: (Number, &'a [u8]),
    /// A hint for a walk opening regular files in the order getdents64 gave them.
    listing: Option<Listing<'a>>,
    /// The pipes.
    pipes: pipe::Pipes<'a>,
    /// The locks between processes.
    locks: lock::Locks<'a>,
    /// The event counters and epoll sets.
    events: event::Events,
    /// The inotify instances and what they watch.
    inotify: inotify::Inotify,
    /// The sockets whose connections leave the world.
    links: link::Links,
    unix: &'a mut [unix::Endpoint; link::LINKS],
    peers: &'a mut [unix::Peer; unix::LOCAL_PEERS],
    ptys: &'a mut [pty::Pty; pty::MAX_PTYS],
    root: Number,
    heap: Heap,
    /// The guest counter at the call being answered, for the heap's hold times.
    now: u64,
    /// The layer the program writes, if the world has one.
    layer: Option<LayerZone<'a>>,
    /// The changes made to the layer in this world.
    changes: u64,
    /// The shared writable mappings of the layer's files, written back to them.
    shared: shared::Shared,
    /// The wall clock, read from the guest counter.
    clock: Clock,
    /// The world's threads.
    threads: thread::Threads,
    /// The CPUs the program is told it may run on.
    cpus: u32,
    /// The processor features the program is told of.
    caps: caps::Caps,
    /// The thread slots whose waits a signal must cut short, a bit each.
    interrupts: u64,
    /// The thread slots that may have a signal due, a bit each: a call of any other asks nothing
    /// more.
    sig_check: u64,
    /// A word the caller reads without the sentry's lock, kept equal to `sig_check`.
    sig_word: Option<&'a AtomicU64>,
    /// The thread slots whose calls wait on the host, a bit each.
    waiting: u64,
    /// The world's next timer on its monotonic clock, in nanoseconds, or `u64::MAX`.
    next_alarm: u64,
    /// A word the caller reads without the sentry's lock: the guest counter at `next_alarm`.
    alarm_word: Option<&'a AtomicU64>,
    /// A word of signals the caller sends from outside the world, a bit each (ADR hku3).
    outside_word: Option<&'a AtomicU64>,
    /// The paths that take no write, as [`read_only`] writes them (ADR rncn).
    read_only: &'a [u8],
    /// The terminal's foreground process group, which a signal from outside goes to (ADR hku3).
    foreground: i64,
    /// The signal actions and pending signals of each process, apart from the process table so
    /// the calls that do not use them read what they did before.
    sigs: &'a mut [signal::Signals; proc::MAX_PROCS],
    /// Whether any thread may have a signal due, or any wait is to be cut short: false for the
    /// calls of a world that sends no signal, which pay this one test.
    active: bool,
    /// The running process's working folder: the description of a folder it opened with `chdir`
    /// or `fchdir`, or the root while it has none.
    cwd: Option<u16>,
    /// The running process's `umask`.
    umask: u32,
    /// The path of the program the running process runs, which `/proc/self/exe` reads.
    exe: selfinfo::ExePath,
    /// A `linkat` whose copy a spill cut short (ADR rncn): the entry number of the file it copies
    /// and the bytes copied, so the call asked again goes on from there.
    link_copy: Option<(Number, u64)>,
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
/// `setpgid` the second, `linkat`, the renames and `epoll_ctl` the third, `symlinkat` its second only.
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
const RWF_READ_HINTS: u64 = 0x1f;
/// The flags of `pwritev2` that only hint at how a write is done: `RWF_HIPRI`, `DSYNC`, `SYNC`,
/// and `NOWAIT` (`RWF_APPEND` changes write semantics and is refused with `ENOTSUP`).
const RWF_WRITE_HINTS: u64 = 0x0f;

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
fn truncate_int_args(nr: u64, args: &mut [u64; 6]) {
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

/// The wall clock of a world: the time at a counter value, and the counter's frequency. Every
/// clock a program reads is answered from it, with no host call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Clock {
    /// The wall clock at the counter's `start`, in nanoseconds since the Unix epoch.
    pub epoch_ns: i64,
    /// The guest counter at `epoch_ns`.
    pub start: u64,
    /// The counter's frequency, in ticks per second.
    pub frequency: u64,
}

struct Listing<'a> {
    folder: Number,
    prefix: &'a [u8],
    children: poet_vm_image::Children<'a>,
    skip: usize,
}

impl<'a> Listing<'a> {
    fn candidate(&mut self, from: Number) -> Option<Entry<'a>> {
        if self.folder != from {
            return None;
        }
        let entry = self.children.nth(core::mem::take(&mut self.skip))?.ok()?;
        let name = if self.prefix.is_empty() {
            entry.path()
        } else {
            entry.path().strip_prefix(self.prefix)?.strip_prefix(b"/")?
        };
        (entry.kind() == Kind::File && poet_vm_image::valid_name(name)).then_some(entry)
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// A sentry over `image`, with the program's memory `mem`, the read set `reads` and the table
    /// of its processes, `table`.
    pub fn new(
        image: Image<'a>,
        mem: M,
        reads: ReadSet<'a>,
        table: &'a mut Processes,
    ) -> Sentry<'a, M> {
        let Processes {
            procs,
            sigs,
            locks,
            descs,
            pipes,
            unix,
            peers,
            ptys,
        } = table;
        ptys.fill(pty::Pty::FREE);
        let pipes = pipe::Pipes::new(pipes);
        sigs[0] = signal::Signals::NEW;
        let root = image.root().map(|e| e.number()).unwrap_or(0);
        let procs = proc::Procs::new(procs);
        fd::start_tables(&mut procs.procs[0].fds, descs);
        Sentry {
            image,
            mem,
            reads,
            procs,
            descs,
            file: (Number::MAX, &[]),
            listing: None,
            pipes,
            locks: lock::Locks::new(locks),
            events: event::Events::new(),
            inotify: inotify::Inotify::new(),
            links: link::Links::new(),
            unix,
            peers,
            ptys,
            root,
            heap: Heap::EMPTY,
            now: 0,
            layer: None,
            changes: 0,
            shared: shared::Shared::default(),
            clock: Clock::default(),
            threads: thread::Threads::new(),
            cpus: 1,
            caps: caps::Caps {
                hwcap: 0,
                hwcap2: 0,
            },
            interrupts: 0,
            sig_check: 0,
            sig_word: None,
            waiting: 0,
            next_alarm: timer::NONE,
            alarm_word: None,
            outside_word: None,
            read_only: &[],
            foreground: process::PID,
            active: false,
            cwd: None,
            umask: cwd::DEFAULT_UMASK,
            exe: selfinfo::ExePath::NONE,
            link_copy: None,
            sigs,
        }
    }

    /// The same sentry with the world's wall clock.
    pub fn with_clock(mut self, clock: Clock) -> Sentry<'a, M> {
        self.clock = clock;
        self
    }

    /// The same sentry, telling the program it may run on `cpus` CPUs, from 1 to 64:
    /// the host's, so a program sizes its threads to the machine.
    pub fn with_cpus(mut self, cpus: u32) -> Sentry<'a, M> {
        self.cpus = cpus.clamp(1, 64);
        self
    }

    /// The same sentry, telling each program it starts of the processor features `caps`, in its
    /// `AT_HWCAP` and `AT_HWCAP2` and in `/proc/cpuinfo`. None by default.
    pub fn with_caps(mut self, caps: caps::Caps) -> Sentry<'a, M> {
        self.caps = caps;
        self
    }

    /// Keeps the thread slots that may have a signal due in `word` as well, a bit each, stored
    /// with release ordering each time they change. A caller that runs the sentry under
    /// a lock reads it, with acquire ordering, without the lock: a slot whose bit is clear has no
    /// signal due, and [`Sentry::signal_due`] would answer `false` for it.
    pub fn with_signal_word(mut self, word: &'a AtomicU64) -> Sentry<'a, M> {
        word.store(self.sig_check, Ordering::Release);
        self.sig_word = Some(word);
        self
    }

    /// Keeps the guest counter at the world's next timer in `word` as well ([`Sentry::alarm_ticks`]),
    /// stored with release ordering each time it changes. A caller reads it without the lock to
    /// wait no longer than the timer, then calls [`Sentry::fire_alarms`].
    pub fn with_alarm_word(mut self, word: &'a AtomicU64) -> Sentry<'a, M> {
        word.store(self.alarm_ticks(), Ordering::Release);
        self.alarm_word = Some(word);
        self
    }

    /// Gives the sentry the word of signals the caller sends from outside the world, a bit for
    /// each signal's number, checked at calls, after waits and on guest IRQs (ADR hku3).
    pub fn with_outside_word(mut self, word: &'a AtomicU64) -> Sentry<'a, M> {
        self.outside_word = Some(word);
        self
    }

    /// Gives the sentry the paths of the world that take no write, a list [`read_only::encode`]
    /// wrote (ADR rncn): a change at or under one is `EROFS`.
    pub fn with_read_only(mut self, list: &'a [u8]) -> Sentry<'a, M> {
        self.read_only = list;
        self
    }

    /// Gives the sentry its arena. Until then, every call that needs memory is `ENOMEM`.
    pub fn with_heap(mut self, heap: Heap) -> Sentry<'a, M> {
        self.heap = heap;
        self
    }

    /// Sets the guest counter at the call that is about to be answered. The heap's hold times are
    /// counted from it.
    pub fn at(&mut self, now: u64) {
        self.now = now;
    }

    /// The next block of memory to give back to the host, if one is due. The
    /// caller asks the host for each in turn, after the call that freed it.
    pub fn release_due(&mut self) -> Option<Release> {
        self.mem.release_due(self.now)
    }

    /// Whether every byte of `[addr, addr + len)` is mapped in the program's address space, so a
    /// touch there is backed rather than the program's fault.
    pub fn covers(&self, addr: u64, len: u64) -> bool {
        self.heap.covers(addr, len)
    }

    /// The `PROT_*` bits mapped at `addr`, or `None` when `addr` is unmapped.
    pub fn prot_at(&self, addr: u64) -> Option<u8> {
        self.heap.prot_at(addr)
    }

    /// The uniform non-zero protection of the whole 2 MiB block at `block_va`, or `None` when
    /// per-page level 3 entries are needed.
    pub fn block_prot(&self, block_va: u64) -> Option<u8> {
        self.heap.block_prot(block_va)
    }

    /// Records a loaded ELF segment's virtual range and `PROT_*` bits on the active address space.
    pub fn register_segment(&mut self, start: u64, end: u64, prot_bits: u64) {
        self.heap.add_region(start, end, prot_bits);
    }

    /// Allocation category for a covered translation fault.
    #[cfg(feature = "counts")]
    pub fn fault_origin(&self, addr: u64) -> pool::Origin {
        self.heap.fault_origin(addr)
    }

    /// The guest's memory, to change: a fault backs a page through it.
    pub fn memory_mut(&mut self) -> &mut M {
        &mut self.mem
    }

    /// The read set, as the run leaves it.
    pub fn reads(&self) -> &ReadSet<'a> {
        &self.reads
    }

    /// The guest's memory, as the run leaves it.
    pub fn memory(&self) -> &M {
        &self.mem
    }

    // The host checked the exact path component by component in the immutable image.
    // Only private forks are admitted. No other thread can change a pathname
    // between this comparison and the open. No call can import another descriptor.
    fn scoped_call(&self, call: u64, args: [u64; 6]) -> bool {
        match call {
            nr::EXIT | nr::EXIT_GROUP | nr::WAIT4 | nr::CLOSE => true,
            nr::CLONE => args[0] == 17, // SIGCHLD alone, no shared address space
            nr::READ => args[0] >= 3,
            nr::WRITE => matches!(args[0], 1 | 2),
            nr::OPENAT if args[0] == flags::AT_FDCWD && args[2] == 0 => {
                let path = &self.read_only[1..];
                path.iter().position(|&b| b == 0).is_some_and(|end| {
                    end > 0 && self.path(args[1]).is_ok_and(|name| name == &path[..end])
                })
            }
            _ => false,
        }
    }

    /// Answers one system call from the program. A call that would wait while a signal is due
    /// for the thread is `EINTR` instead.
    pub fn syscall(&mut self, nr: u64, mut args: [u64; 6]) -> Step {
        // A descriptor is an `int`: Linux reads the low 32 bits, and a C library may leave the
        // upper 32 of the register zero, so `AT_FDCWD` (-100) can arrive as 0xffffff9c.
        truncate_int_args(nr, &mut args);
        if self.read_only.first() == Some(&read_only::SINGLE_READ) && !self.scoped_call(nr, args) {
            return Step::Return(-errno::EACCES);
        }
        // A timer whose time has come, and a signal from outside, signal before the call is
        // answered.
        self.fire_alarms();
        self.take_outside();
        // Keep clock reads under the same memory and signal checks while
        // skipping the file, socket and thread dispatchers.
        if nr == nr::CLOCK_GETTIME {
            return Step::Return(self.clock_gettime(args[0], args[1]));
        }
        if nr == nr::GETTIMEOFDAY {
            return Step::Return(self.gettimeofday(args[0], args[1]));
        }
        // Every descriptor closes the same way. An immutable image file can also go
        // straight to read_file. Streams, devices and writable worlds still dispatch below.
        if nr == nr::CLOSE {
            return Step::Return(self.close(args[0]));
        }
        if nr == nr::READ
            && self.layer.is_none()
            && self
                .desc_index(args[0])
                .is_some_and(|d| matches!(self.descs[d].slot, Slot::File { .. }))
        {
            return Step::Return(self.read(args[0], args[1], args[2]));
        }
        // `readv` reads into its first buffer that is not empty, a short read Linux allows too, so
        // every kind of descriptor answers it as it answers `read`.
        // `preadv2` is the same at an offset, or at the file's position when the offset is -1; the
        // flags are hints for a read, so a known one changes nothing and an unknown one is refused.
        let nr = if nr == nr::READV || nr == nr::PREADV || nr == nr::PREADV2 {
            if nr == nr::PREADV2 && args[5] & !RWF_READ_HINTS != 0 {
                return Step::Return(-errno::ENOTSUP);
            }
            let at = args[3];
            match self.first_buffer(args[1], args[2]) {
                Ok(Some((base, len))) => {
                    args[1] = base;
                    args[2] = len;
                    if nr == nr::PREADV || (nr == nr::PREADV2 && at as i64 != -1) {
                        nr::PREAD64
                    } else {
                        nr::READ
                    }
                }
                Ok(None) => return Step::Return(0),
                Err(e) => return Step::Return(-e),
            }
        } else if nr == nr::PWRITEV2 {
            if args[5] & !RWF_WRITE_HINTS != 0 {
                return Step::Return(-errno::ENOTSUP);
            }
            if args[3] as i64 == -1 {
                nr::WRITEV
            } else {
                nr::PWRITEV
            }
        } else {
            nr
        };
        // A shared mapping of a file is written back before a call ends, moves or syncs it.
        if let Some(step) = self.shared_before(nr, args) {
            return step;
        }
        // The calls about the process, its standard streams and its devices are the same in every
        // world.
        if proc::is_proc_call(nr)
            && let Some(step) = self.proc_call(nr, args)
        {
            return step;
        }
        if let Some(step) = self.thread_call(nr, args) {
            return step;
        }
        if signal::is_signal_call(nr)
            && let Some(step) = self.signal_call(nr, args)
        {
            return step;
        }
        if let Some(step) = self.timer_call(nr, args) {
            return step;
        }
        // A call on a standard stream or a pipe, or one that makes descriptors.
        if let Some(step) = self.descriptor_call(nr, args) {
            return self.check_forward(step);
        }
        if let Some(value) = self.process_call(nr, args) {
            return Step::Return(value);
        }
        match nr {
            nr::EXECVE => return self.execve(flags::AT_FDCWD, args[0], args[1], args[2], 0),
            nr::EXECVEAT => return self.execve(args[0], args[1], args[2], args[3], args[4]),
            _ => {}
        }
        let step = match self.device_call(nr, args) {
            Some(step) => step,
            None => self.syscall_on_slot(nr, args),
        };
        // A new descriptor is close-on-exec when it was opened so.
        if let (nr::OPENAT, Step::Return(fd)) = (nr, step) {
            self.mark_cloexec(fd, args[2] & exec::O_CLOEXEC != 0);
        }
        self.check_forward(step)
    }

    /// The first buffer of the `iovec` table at `iov`, `count` long, that is not empty; `None` when
    /// every one is.
    fn first_buffer(&self, iov: u64, count: u64) -> Result<Option<(u64, u64)>, i64> {
        if count > 1024 {
            return Err(errno::EINVAL);
        }
        for i in 0..count {
            let entry = self.mem.bytes(iov + i * 16, 16).ok_or(errno::EFAULT)?;
            let word =
                |at: usize| u64::from_le_bytes(entry[at..at + 8].try_into().unwrap_or([0; 8]));
            let (base, len) = (word(0), word(8));
            if len as i64 > 0 {
                return Ok(Some((base, len)));
            }
            if (len as i64) < 0 {
                return Err(errno::EINVAL);
            }
        }
        Ok(None)
    }

    /// A call the host answers by reading or writing the program's memory has its buffers checked
    /// here, so the host finds them backed: one the memory does not hold is `EFAULT`.
    fn check_forward(&mut self, step: Step) -> Step {
        let Step::Forward { nr, args } = step else {
            return step;
        };
        if nr == nr::EXIT_GROUP {
            self.cleanup_unlinked();
        }
        let ok = match nr {
            nr::WRITE => self.buffer(args[1], args[2]),
            nr::READ => self.buffer_mut(args[1], args[2]),
            nr::GETRANDOM => self.buffer_mut(args[0], args[1]),
            nr::WRITEV if args[2] <= 1024 => {
                self.buffer(args[1], args[2] * 16)
                    && (0..args[2]).all(|i| {
                        let at = args[1] + i * 16;
                        let word = |n: u64| {
                            self.mem
                                .bytes(at + n, 8)
                                .map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
                        };
                        match (word(0), word(8)) {
                            (Some(base), Some(len)) => self.buffer(base, len),
                            _ => false,
                        }
                    })
            }
            _ => true,
        };
        if ok {
            step
        } else {
            Step::Return(-errno::EFAULT)
        }
    }

    /// Whether `len` bytes at `addr` are readable through the memory, which backs them.
    fn buffer(&self, addr: u64, len: u64) -> bool {
        len == 0 || usize::try_from(len).is_ok_and(|n| self.mem.bytes(addr, n).is_some())
    }

    /// Whether `len` bytes at `addr` are writable through the memory, which backs them and, for
    /// memory a `fork` shares, copies them first: a call the host answers by writing them needs
    /// the blocks to be the process's own.
    fn buffer_mut(&mut self, addr: u64, len: u64) -> bool {
        len == 0 || usize::try_from(len).is_ok_and(|n| self.mem.bytes_mut(addr, n).is_some())
    }

    /// Answers a call about the image or the layer: every call but the process's and the devices'.
    fn syscall_on_slot(&mut self, nr: u64, args: [u64; 6]) -> Step {
        if self.layer.is_some()
            && let Some(step) = self.layer_call(nr, args)
        {
            return step;
        }
        let value = match nr {
            nr::FCNTL if lock::is_lock_command(args[1]) => {
                return self.record_lock(args[0], args[1], args[2]);
            }
            nr::FCNTL => self.fcntl(args[0], args[1], args[2]),
            nr::FLOCK => return self.flock(args[0], args[1]),
            nr::STATFS => self.statfs(args[0], args[1]),
            nr::FADVISE64 => self.slot(args[0]).map_or_else(|e| -e, |_| 0),
            nr::FSTATFS => match self.slot(args[0]) {
                Ok(_) => self.write_statfs(args[1], false),
                Err(e) => -e,
            },
            nr::FACCESSAT => self.faccessat(args[0], args[1], args[2], 0),
            nr::FACCESSAT2 => self.faccessat(args[0], args[1], args[2], args[3]),
            nr::OPENAT => match self.openat(args[0], args[1], args[2]) {
                Ok(v) => v,
                Err(number) => return self.open_fifo(number, args[2]),
            },
            nr::CLOSE => self.close(args[0]),
            nr::CLOSE_RANGE => self.close_range(args[0], args[1], args[2]),
            nr::READ => self.read(args[0], args[1], args[2]),
            nr::LSEEK => self.lseek(args[0], args[1] as i64, args[2]),
            nr::GETDENTS64 => self.getdents(args[0], args[1], args[2]),
            nr::FSTAT => self.fstat(args[0], args[1]),
            nr::BRK => self.heap_brk(args[0]),
            nr::MMAP => self.heap_mmap(args[0], args[1], args[2], args[3], args[4], args[5]),
            nr::MUNMAP if self.in_image(args[0], args[1]) => self.image_range_call(args[0]),
            nr::MUNMAP => self.heap.munmap(&mut self.mem, args[0], args[1]),
            // A mapping of an image file stays where the image is.
            nr::MREMAP if self.in_image(args[0], args[1]) => -errno::ENOSYS,
            nr::MREMAP => self
                .heap
                .mremap(&mut self.mem, args[0], args[1], args[2], args[3])
                .map_or_else(|e| -e, |a| a as i64),
            nr::MPROTECT if self.in_image(args[0], args[1]) => match args[2] & heap::prot::WRITE {
                0 => self.image_range_call(args[0]),
                _ => -errno::ENOSYS,
            },
            nr::MPROTECT => self.heap.mprotect(&mut self.mem, args[0], args[1], args[2]),
            nr::MADVISE if self.in_image(args[0], args[1]) => self.image_range_call(args[0]),
            nr::MADVISE => self.heap_madvise(args[0], args[1], args[2]),
            nr::MINCORE => self.mincore(args[0], args[1], args[2]),
            // With no shared mapping of a file there is nothing to write: `shared_before` answers
            // when there is one.
            nr::MSYNC if !args[0].is_multiple_of(heap::PAGE) => -errno::EINVAL,
            nr::MSYNC if !self.heap.covers(args[0], args[1].max(1)) => -errno::ENOMEM,
            nr::MSYNC => 0,
            nr::NEWFSTATAT => self.newfstatat(args[0], args[1], args[2], args[3]),
            nr::PREAD64 => self.pread(args[0], args[1], args[2], args[3]),
            nr::READLINKAT => self.readlinkat(args[0], args[1], args[2], args[3]),
            nr::WRITE | nr::PWRITE64 | nr::PWRITEV => -errno::EBADF,
            // A world without a layer is sealed: every change is refused.
            nr::MKDIRAT
            | nr::MKNODAT
            | nr::UNLINKAT
            | nr::SYMLINKAT
            | nr::RENAMEAT
            | nr::RENAMEAT2
            | nr::TRUNCATE
            | nr::FTRUNCATE
            | nr::FCHMOD
            | nr::FCHMODAT
            | nr::LINKAT
            | nr::FCHOWNAT
            | nr::UTIMENSAT => -errno::EROFS,
            nr::FCHOWN => match self.slot(args[0]) {
                Ok(_) => -errno::EROFS,
                Err(e) => -e,
            },
            nr::FSYNC | nr::FDATASYNC => match self.slot(args[0]) {
                Ok(_) => 0,
                Err(e) => -e,
            },
            // Anything else, and the program's end, goes to the host, which refuses an unknown call.
            // Event counters and epoll sets, last, so the calls of every world do not
            // test for them first.
            nr::EVENTFD2
            | nr::EPOLL_CREATE1
            | nr::EPOLL_CTL
            | nr::EPOLL_PWAIT
            | nr::EPOLL_PWAIT2 => {
                return self
                    .event_call(nr, args)
                    .unwrap_or(Step::Forward { nr, args });
            }
            // inotify.
            nr::INOTIFY_INIT1 | nr::INOTIFY_ADD_WATCH | nr::INOTIFY_RM_WATCH => {
                return self
                    .inotify_call(nr, args)
                    .unwrap_or(Step::Forward { nr, args });
            }
            _ => return Step::Forward { nr, args },
        };
        Step::Return(value)
    }

    /// Answers a call of a world with a layer, or gives `None` for a call the layer does not
    /// change: the memory calls and the writes to descriptors 1 and 2.
    fn layer_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        // While the layer has no change, it shows the image alone: the reads take the sealed
        // world's paths, by number, and only a change moves the world to paths.
        if self.changes == 0 {
            let read_only =
                a[2] & (flags::ACCMODE | flags::CREAT | flags::TRUNC | flags::APPEND) == 0;
            let r = match nr {
                nr::OPENAT if read_only => match self.l_open_image(a[0], a[1], a[2]) {
                    Ok(fd) => Some(fd),
                    Err(Flow::Err(e)) => Some(-e),
                    Err(Flow::Fifo(number)) => return Some(self.open_fifo(number, a[2])),
                    Err(Flow::Spill { first, count }) => return Some(Step::Spill { first, count }),
                },
                nr::NEWFSTATAT => Some(self.newfstatat(a[0], a[1], a[2], a[3])),
                nr::FSTAT => Some(self.fstat(a[0], a[1])),
                nr::READLINKAT => Some(self.readlinkat(a[0], a[1], a[2], a[3])),
                nr::GETDENTS64 => Some(self.l_getdents_image(a[0], a[1], a[2])),
                // A path that takes no write is found by its path, which the image's calls lack.
                nr::FACCESSAT | nr::FACCESSAT2 | nr::STATFS
                    if self.read_only.first().is_some_and(|&b| b != 0) =>
                {
                    None
                }
                nr::FACCESSAT => Some(self.faccessat(a[0], a[1], a[2], 0)),
                nr::STATFS => Some(self.statfs(a[0], a[1])),
                nr::FACCESSAT2 => Some(self.faccessat(a[0], a[1], a[2], a[3])),
                _ => None,
            };
            if let Some(v) = r {
                return Some(Step::Return(v));
            }
        }
        let r: Result<i64, Flow> = match nr {
            nr::OPENAT => self.l_openat(a[0], a[1], a[2], a[3]),
            nr::CLOSE => Ok(self.close(a[0])),
            nr::READ => Ok(self.l_read(a[0], a[1], a[2])),
            nr::PREAD64 => Ok(self.l_pread(a[0], a[1], a[2], a[3])),
            nr::WRITE => self.write_node(a[0], a[1], a[2], None),
            nr::PWRITE64 if (a[3] as i64) < 0 => Err(Flow::Err(errno::EINVAL)),
            nr::PWRITE64 => self.write_node(a[0], a[1], a[2], Some(a[3])),
            // A vector to a file; a write to a standard stream goes on to the host, and a
            // positional one to a descriptor that is no file is `ESPIPE`, as for `pwrite64`.
            nr::WRITEV if self.is_node(a[0]) => self.write_vector(a[0], a[1], a[2], None),
            nr::PWRITEV if (a[3] as i64) < 0 => Err(Flow::Err(errno::EINVAL)),
            nr::PWRITEV if self.is_node(a[0]) => self.write_vector(a[0], a[1], a[2], Some(a[3])),
            nr::PWRITEV => match self.slot(a[0]) {
                Ok(_) => Err(Flow::Err(errno::ESPIPE)),
                Err(e) => Err(Flow::Err(e)),
            },
            nr::LSEEK => Ok(self.l_lseek(a[0], a[1] as i64, a[2])),
            nr::GETDENTS64 => Ok(self.l_getdents(a[0], a[1], a[2])),
            nr::FSTAT => Ok(self.l_fstat(a[0], a[1])),
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(a[1]) => {
                Ok(self.l_fstat(a[0], a[2]))
            }
            nr::NEWFSTATAT => Ok(self.l_newfstatat(a[0], a[1], a[2], a[3])),
            nr::READLINKAT => Ok(self.l_readlinkat(a[0], a[1], a[2], a[3])),
            nr::FACCESSAT => Ok(self.l_faccessat(a[0], a[1], a[2], 0)),
            nr::STATFS => Ok(self.l_statfs(a[0], a[1])),
            nr::FACCESSAT2 => Ok(self.l_faccessat(a[0], a[1], a[2], a[3])),
            nr::MKDIRAT => self.l_mkdirat(a[0], a[1], a[2]),
            nr::MKNODAT => self.l_mknodat(a[0], a[1], a[2]),
            nr::UNLINKAT => self.l_unlinkat(a[0], a[1], a[2]),
            nr::RENAMEAT => self.l_renameat2(a[0], a[1], a[2], a[3], 0),
            nr::RENAMEAT2 => self.l_renameat2(a[0], a[1], a[2], a[3], a[4]),
            nr::SYMLINKAT => self.l_symlinkat(a[0], a[1], a[2]),
            nr::TRUNCATE => self.l_truncate(a[0], a[1]),
            nr::FTRUNCATE => self.l_ftruncate(a[0], a[1]),
            nr::FCHMOD => self.l_fchmod(a[0], a[1]),
            nr::FCHMODAT => self.l_fchmodat(a[0], a[1], a[2]),
            nr::LINKAT => self.l_linkat(a[0], a[1], a[2], a[3], a[4]),
            nr::FCHOWN => self.l_fchown(a[0], a[1], a[2]),
            nr::FCHOWNAT => self.l_fchownat(a[0], a[1], a[2], a[3], a[4]),
            nr::UTIMENSAT => self.l_utimensat(a[0], a[1], a[2], a[3]),
            nr::FSYNC | nr::FDATASYNC => self.slot(a[0]).map(|_| 0).map_err(Flow::Err),
            _ => return None,
        };
        Some(match r {
            Ok(v) => Step::Return(v),
            Err(Flow::Err(e)) => Step::Return(-e),
            Err(Flow::Spill { first, count }) => Step::Spill { first, count },
            Err(Flow::Fifo(number)) => self.open_fifo(number, a[2]),
        })
    }

    /// Whether the program's string at `addr` is empty.
    fn is_empty_path(&self, addr: u64) -> bool {
        self.mem.bytes(addr, 1).is_some_and(|b| b[0] == 0)
    }

    fn heap_brk(&mut self, addr: u64) -> i64 {
        self.heap.brk(&mut self.mem, addr) as i64
    }

    fn heap_mmap(
        &mut self,
        addr: u64,
        len: u64,
        prot: u64,
        flags: u64,
        fd: u64,
        offset: u64,
    ) -> i64 {
        // A mapping that is not anonymous maps the file `fd`.
        if flags & heap::map::ANONYMOUS == 0 {
            return self
                .file_mmap(addr, len, prot, flags, fd, offset)
                .map_or_else(|e| -e, |addr| addr as i64);
        }
        match self.heap.mmap(&mut self.mem, addr, len, prot, flags) {
            Ok(addr) => addr as i64,
            Err(e) => -e,
        }
    }

    /// `munmap`, `mprotect` to read-only and `madvise` on the image's range: the image's pages do
    /// not change, so there is nothing to do but check the address.
    fn image_range_call(&self, addr: u64) -> i64 {
        if !addr.is_multiple_of(heap::PAGE) {
            -errno::EINVAL
        } else {
            0
        }
    }

    fn heap_madvise(&mut self, addr: u64, len: u64, advice: u64) -> i64 {
        self.heap.madvise(&mut self.mem, addr, len, advice)
    }

    /// `mincore`: a byte for each page of `[addr, addr + len)` into `vec`, 1 for every page,
    /// since a world keeps no page of its memory or its image anywhere but in memory. A range
    /// with a page that is not mapped is `ENOMEM`, an address off a page `EINVAL`, and a `vec`
    /// the program cannot write `EFAULT`, as on Linux.
    fn mincore(&mut self, addr: u64, len: u64, vec: u64) -> i64 {
        if !addr.is_multiple_of(heap::PAGE) {
            return -errno::EINVAL;
        }
        let Some(span) = heap::page_span(len) else {
            return -errno::ENOMEM;
        };
        if span == 0 {
            return 0;
        }
        if !self.in_image(addr, span) && !self.heap.maps(addr, span) {
            return -errno::ENOMEM;
        }
        // A page's byte at a time would cost a check for each; a chunk of a page of bytes at most.
        let pages = span / heap::PAGE;
        let mut done = 0;
        while done < pages {
            let n = (pages - done).min(heap::PAGE);
            match vec
                .checked_add(done)
                .and_then(|at| self.mem.bytes_mut(at, n as usize))
            {
                Some(out) => out.fill(1),
                None => return -errno::EFAULT,
            }
            done += n;
        }
        0
    }

    /// The length of the NUL-terminated path at `addr`, which is at most `PATH_MAX` bytes without
    /// its NUL. The path itself is read in place from the program's memory: nothing is copied.
    fn path_len(&self, addr: u64) -> Result<usize, i64> {
        let mut len = 0usize;
        loop {
            if len >= PATH_MAX {
                return Err(errno::ENAMETOOLONG);
            }
            let at = addr.checked_add(len as u64).ok_or(errno::EFAULT)?;
            // A chunk where the memory allows it, else a byte: a path may end at a boundary.
            let chunk = if self.mem.bytes(at, 64).is_some() {
                64
            } else {
                1
            };
            let bytes = self.mem.bytes(at, chunk).ok_or(errno::EFAULT)?;
            if let Some(nul) = bytes.iter().position(|&b| b == 0) {
                return if len + nul > PATH_MAX {
                    Err(errno::ENAMETOOLONG)
                } else {
                    Ok(len + nul)
                };
            }
            len += bytes.len();
        }
    }

    /// The path of `len` bytes at `addr`, borrowed from the program's memory.
    fn path(&self, addr: u64) -> Result<&[u8], i64> {
        let len = self.path_len(addr)?;
        self.mem.bytes(addr, len).ok_or(errno::EFAULT)
    }

    /// Looks a path up from `from`, following links within the image, and records the lookup.
    /// Gives the number of the entry found.
    fn lookup(&self, from: Number, path: &[u8], last: Last) -> Result<Entry<'a>, i64> {
        if path.is_empty() {
            return Err(errno::ENOENT);
        }
        // The path is the program's, borrowed for this call; the entry found is the image's.
        match poet_vm_image::resolve(&self.image, from, path, last, Some(&self.reads)) {
            Ok(entry) => Ok(entry),
            Err(Stop::NotFound { .. }) => Err(errno::ENOENT),
            // `..` at the root stays at the root, as on Linux: resolved again by name.
            Err(Stop::AboveRoot) => self.lookup_by_name(from, path, last),
            Err(Stop::NotAFolder { .. }) => Err(errno::ENOTDIR),
            Err(Stop::Loop) => Err(errno::ELOOP),
            // An absolute target: the world's root is the image's, so the path is resolved
            // again from it, by name.
            Err(Stop::Leaves { .. }) => self.lookup_by_name(from, path, last),
            Err(Stop::Damaged(_)) => Err(errno::EIO),
        }
    }

    /// Resolves `path` from `from` by name, through every symlink, absolute targets from the
    /// world's root: the way a path is resolved when carboy's own resolution stops at a symlink
    /// with an absolute target.
    fn lookup_by_name(&self, from: Number, path: &[u8], last: Last) -> Result<Entry<'a>, i64> {
        let mut out = layer::PathBuf::root();
        layer::image_path(&self.image, from, &mut out)?;
        let tree = layer::ImageTree(&self.image);
        layer::resolve_path(
            &tree,
            path,
            last == Last::Follow,
            &mut out,
            &|st| self.reads.record(Access::Stat, st.number),
            &|p| self.reads.record_miss(&[p]),
        )?;
        let path = out.as_bytes();
        let entry = if path.is_empty() {
            self.image.root().map(Some)
        } else {
            self.image.find(path)
        };
        entry.map_err(|_| errno::EIO)?.ok_or(errno::ENOENT)
    }

    /// The folder `dirfd` names, or the working folder for `AT_FDCWD`.
    fn base(&self, dirfd: u64) -> Result<Number, i64> {
        if dirfd == flags::AT_FDCWD {
            return self.cwd_number();
        }
        match self.slot(dirfd)? {
            Slot::Folder { number, .. } => Ok(number),
            // While the layer has no change, its folders are the image's.
            Slot::Node {
                folder: true,
                number,
                ..
            } if self.changes == 0 => Ok(number),
            Slot::File { .. }
            | Slot::Node { .. }
            | Slot::Device { .. }
            | Slot::Proc { .. }
            | Slot::Stream(_)
            | Slot::Pipe { .. }
            | Slot::Socket { .. }
            | Slot::Link { .. }
            | Slot::Event(_)
            | Slot::Epoll(_)
            | Slot::Inotify(_)
            | Slot::Pty { .. } => Err(errno::ENOTDIR),
        }
    }

    /// The folder `dirfd` names for `path`: Linux ignores `dirfd` when `path` is absolute.
    pub(crate) fn base_for(&self, dirfd: u64, path: &[u8]) -> Result<Number, i64> {
        if path.starts_with(b"/") {
            return Ok(self.root);
        }
        self.base(dirfd)
    }

    /// The entry a number names, borrowed from the image.
    fn entry(&self, number: Number) -> Result<Entry<'a>, i64> {
        self.image.entry(number).map_err(|_| errno::EIO)
    }

    /// The bytes of the image's file `number`, which a slot names by its number.
    pub(crate) fn image_bytes(&self, number: Number) -> Result<&'a [u8], i64> {
        let entry = self.entry(number)?;
        self.image.content(&entry).map_err(|_| errno::EIO)
    }

    /// The bytes of the image's file `number`, kept for the next read: the image does not change
    /// while a world runs.
    pub(crate) fn file_bytes(&mut self, number: Number) -> Result<&'a [u8], i64> {
        if self.file.0 != number {
            self.file = (number, self.image_bytes(number)?);
        }
        Ok(self.file.1)
    }

    /// `openat` in a sealed world. Nothing is written to, but a FIFO, which an open to write
    /// joins as one to read does ([`Self::open_fifo`]); `Err` is the FIFO's entry.
    fn openat(
        &mut self,
        dirfd: u64,
        path_addr: u64,
        open_flags: u64,
    ) -> Result<i64, poet_vm_image::Number> {
        if open_flags & (flags::CREAT | flags::TRUNC | flags::APPEND) != 0 {
            return Ok(-errno::EROFS);
        }
        let write = open_flags & flags::ACCMODE != 0;
        let result = (|| -> Result<usize, Flow> {
            let len = self.path_len(path_addr)?;
            let path = self.mem.bytes(path_addr, len).ok_or(errno::EFAULT)?;
            let from = self.base_for(dirfd, path)?;
            let listed = self.listing.as_mut().and_then(|l| l.candidate(from));
            let found = if let Some(entry) = listed.filter(|e| e.name() == path) {
                self.reads.record(Access::Lookup, entry.number());
                Ok(entry)
            } else {
                self.lookup(from, path, Last::Follow)
            };
            let entry = match found {
                Ok(entry) => entry,
                Err(_) if write => return Err(Flow::Err(errno::EROFS)),
                Err(e) => return Err(Flow::Err(e)),
            };
            let number = entry.number();
            if entry.kind() == Kind::Fifo && open_flags & flags::DIRECTORY != 0 {
                return Err(Flow::Err(errno::ENOTDIR));
            }
            if let Some(Err(fifo @ Flow::Fifo(_))) = layer::open_node(entry.kind(), number) {
                self.reads.record(Access::Open, number);
                return Err(fifo);
            }
            if write {
                return Err(Flow::Err(errno::EROFS));
            }
            self.reads.record(Access::Open, number);
            let slot = match entry.kind() {
                Kind::Folder => Slot::Folder {
                    number,
                    position: 0,
                },
                _ if open_flags & flags::DIRECTORY != 0 => return Err(Flow::Err(errno::ENOTDIR)),
                kind => {
                    if let Some(Err(flow)) = layer::open_node(kind, number) {
                        return Err(flow);
                    }
                    // The lookup has the entry: its bytes are kept for the reads that follow.
                    self.file = (number, self.image.content(&entry).map_err(|_| errno::EIO)?);
                    Slot::File { number, offset: 0 }
                }
            };
            Ok(self.install(slot)?)
        })();
        match result {
            Ok(fd) => Ok(fd as i64),
            Err(Flow::Fifo(number)) => Err(number),
            Err(Flow::Err(e)) => Ok(-e),
            Err(Flow::Spill { .. }) => Ok(-errno::EIO),
        }
    }

    /// `fcntl`, but its lock commands, which the `lock` module answers
    ///. A duplicate names the same description, so it shares the offset and the status flags; the
    /// close-on-exec mark is the descriptor's.
    fn fcntl(&mut self, fd: u64, cmd: u64, arg: u64) -> i64 {
        let Some(desc) = self.desc(fd) else {
            return -errno::EBADF;
        };
        let nonblock = if desc.nonblock { fd::O_NONBLOCK } else { 0 };
        match cmd {
            F_GETFD => i64::from(self.is_cloexec(fd)),
            F_SETFD => {
                self.mark_cloexec(fd as i64, arg & FD_CLOEXEC != 0);
                0
            }
            // `O_NONBLOCK`, and a layer file's `O_APPEND`, are the status flags a program may
            // change; the others are kept as they were opened.
            F_SETFL => {
                if let Some(d) = self.desc_index(fd).and_then(|d| self.desc_at_mut(d)) {
                    d.nonblock = arg & fd::O_NONBLOCK != 0;
                    if let Slot::Node { append, .. } = &mut d.slot {
                        *append = arg & flags::APPEND != 0;
                    }
                }
                0
            }
            F_GETFL => {
                let status = access_mode(&desc.slot);
                (status | nonblock) as i64
            }
            F_DUPFD | F_DUPFD_CLOEXEC => self.dupfd(fd, arg, cmd == F_DUPFD_CLOEXEC),
            // A pipe's size is fixed at Linux's default; a smaller one is answered with it.
            pipe::F_GETPIPE_SZ | pipe::F_SETPIPE_SZ => match desc.slot {
                Slot::Stream(_) | Slot::Pipe { .. }
                    if cmd == pipe::F_SETPIPE_SZ && arg > PIPE_SIZE as u64 =>
                {
                    -pipe::EPERM
                }
                Slot::Stream(_) | Slot::Pipe { .. } => PIPE_SIZE as i64,
                _ => -errno::EBADF,
            },
            _ => -errno::EINVAL,
        }
    }

    fn read(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        self.read_file(fd, buf, count, None)
    }

    fn pread(&mut self, fd: u64, buf: u64, count: u64, at: u64) -> i64 {
        if (at as i64) < 0 {
            return -errno::EINVAL;
        }
        self.read_file(fd, buf, count, Some(at))
    }

    /// A read of an image file, at `at` or, with `None`, at the descriptor's offset, which then
    /// moves past what was read.
    fn read_file(&mut self, fd: u64, buf: u64, count: u64, at: Option<u64>) -> i64 {
        let Some(d) = self.desc_index(fd) else {
            return -errno::EBADF;
        };
        let Slot::File { number, offset } = self.descs[d].slot else {
            return -errno::EISDIR;
        };
        // The bytes are the image's, borrowed apart from the memory, which the copy writes.
        let data = match self.file_bytes(number) {
            Ok(data) => data,
            Err(e) => return -e,
        };
        let from = at.unwrap_or(offset);
        let start = usize::try_from(from).unwrap_or(usize::MAX).min(data.len());
        let n = (data.len() - start).min(usize::try_from(count).unwrap_or(usize::MAX));
        // Only the bytes copied must be the program's: a read at the end of the file touches none.
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&data[start..start + n]);
        if at.is_none()
            && let Slot::File { offset, .. } = &mut self.descs[d].slot
        {
            *offset = from + n as u64;
        }
        self.reads.record(Access::Read, number);
        n as i64
    }

    /// `readlinkat` of a sealed world: the target of a symlink in the image.
    fn readlinkat(&mut self, dirfd: u64, path_addr: u64, buf: u64, size: u64) -> i64 {
        if (size as i64) <= 0 {
            return -errno::EINVAL;
        }
        let result = (|| -> Result<&'a [u8], i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, Last::NoFollow)?;
            if entry.kind() != Kind::Symlink {
                return Err(errno::EINVAL);
            }
            self.reads.record(Access::Stat, entry.number());
            self.image.link_target(&entry).map_err(|_| errno::EIO)
        })();
        let target = match result {
            Ok(t) => t,
            Err(e) => return -e,
        };
        let n = target.len().min(size as usize);
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&target[..n]);
        n as i64
    }

    fn lseek(&mut self, fd: u64, offset: i64, whence: u64) -> i64 {
        let Some(slot) = self.slot_mut(fd) else {
            return -errno::EBADF;
        };
        let Slot::File {
            number,
            offset: current,
        } = *slot
        else {
            return -errno::ESPIPE;
        };
        let base = match whence {
            flags::SEEK_SET => 0i64,
            flags::SEEK_CUR => current as i64,
            flags::SEEK_END => match self.file_bytes(number) {
                Ok(data) => data.len() as i64,
                Err(e) => return -e,
            },
            _ => return -errno::EINVAL,
        };
        let Some(Slot::File {
            offset: current, ..
        }) = self.slot_mut(fd)
        else {
            return -errno::ESPIPE;
        };
        match base.checked_add(offset) {
            Some(next) if next >= 0 => {
                *current = next as u64;
                next
            }
            _ => -errno::EINVAL,
        }
    }

    fn getdents(&mut self, fd: u64, buf: u64, count: u64) -> i64 {
        let (number, position) = match self.slot(fd) {
            Ok(Slot::Folder { number, position }) => (number, position),
            Ok(_) => return -errno::ENOTDIR,
            Err(e) => return -e,
        };
        let (answer, position) = self.list_image(number, position, buf, count);
        if let Some(Slot::Folder { position: p, .. }) = self.slot_mut(fd) {
            *p = position;
        }
        answer
    }

    /// Lists the image's folder `number` from `position` into `buf`: gives the answer and the
    /// position after it.
    pub(crate) fn list_image(
        &mut self,
        number: Number,
        mut position: u64,
        buf: u64,
        count: u64,
    ) -> (i64, u64) {
        let count = count as usize;
        let parent_of_root = self.root;
        let image = self.image;
        let folder = match image.entry(number) {
            Ok(e) => e,
            Err(_) => return (-errno::EIO, position),
        };
        let mut children = match image.list(&folder) {
            Ok(c) => c,
            Err(_) => return (-errno::EIO, position),
        };
        // The children before this position were given by earlier calls.
        let mut skip = position.saturating_sub(2) as usize;
        self.listing = image.list(&folder).ok().map(|children| Listing {
            folder: number,
            prefix: folder.path(),
            children,
            skip,
        });
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return (-errno::EFAULT, position);
        };
        let mut written = 0usize;
        let outcome = loop {
            // The record for `.` and `..` comes first, then the children in the image's order.
            let (ino, name, kind, child) = match position {
                0 => (folder.number() as u64, &b"."[..], Kind::Folder, false),
                1 => {
                    let parent = image
                        .parent(&folder)
                        .map(|p| p.number())
                        .unwrap_or(parent_of_root);
                    (parent as u64, &b".."[..], Kind::Folder, false)
                }
                _ => {
                    let next = if skip > 0 {
                        let n = skip;
                        skip = 0;
                        children.nth(n)
                    } else {
                        children.next()
                    };
                    match next {
                        Some(Ok(e)) => (e.number() as u64, e.name(), e.kind(), true),
                        Some(Err(_)) => break Err(errno::EIO),
                        None => break Ok(()),
                    }
                }
            };
            let len = dirent_len(name.len());
            if written + len > count {
                // The next record stays for the next call. A buffer too small for it, with
                // nothing written yet, is EINVAL, as on Linux: 0 means the end of the folder.
                break if written == 0 {
                    Err(errno::EINVAL)
                } else {
                    Ok(())
                };
            }
            write_dirent(
                &mut out[written..written + len],
                ino,
                position,
                name,
                kind,
                len,
            );
            if child {
                self.reads.record(Access::List, ino as Number);
            }
            written += len;
            position += 1;
        };
        let answer = match outcome {
            Ok(()) => written as i64,
            Err(e) => -e,
        };
        (answer, position)
    }

    fn fstat(&mut self, fd: u64, buf: u64) -> i64 {
        let number = match self.slot(fd) {
            Ok(Slot::File { number, .. }) | Ok(Slot::Folder { number, .. }) => number,
            Ok(Slot::Node { number, .. }) if self.changes == 0 => number,
            Ok(Slot::Node { .. }) => return -errno::EBADF,
            // A device's, a stream's and a pipe's stat are their own calls'; this is not reached.
            Ok(
                Slot::Device { .. }
                | Slot::Proc { .. }
                | Slot::Stream(_)
                | Slot::Pipe { .. }
                | Slot::Socket { .. }
                | Slot::Link { .. }
                | Slot::Event(_)
                | Slot::Epoll(_)
                | Slot::Inotify(_)
                | Slot::Pty { .. },
            ) => {
                return -errno::EBADF;
            }
            Err(e) => return -e,
        };
        match self.entry(number) {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    fn newfstatat(&mut self, dirfd: u64, path_addr: u64, buf: u64, at_flags: u64) -> i64 {
        if at_flags & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(path_addr) {
            return self.fstat(dirfd, buf);
        }
        let last = if at_flags & flags::AT_SYMLINK_NOFOLLOW != 0 {
            Last::NoFollow
        } else {
            Last::Follow
        };
        let result = (|| -> Result<Entry<'a>, i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Stat, entry.number());
            Ok(entry)
        })();
        match result {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    /// `faccessat`: whether the path exists and the world's user, uid 0, may use it as `mode`
    /// asks. A write is refused with `EROFS` in a sealed world; running needs an execute bit.
    fn faccessat(&mut self, dirfd: u64, path_addr: u64, mode: u64, at_flags: u64) -> i64 {
        if mode & !7 != 0 {
            return -errno::EINVAL;
        }
        let last = if at_flags & flags::AT_SYMLINK_NOFOLLOW != 0 {
            Last::NoFollow
        } else {
            Last::Follow
        };
        let result = (|| -> Result<(Kind, u32), i64> {
            let path = self.path(path_addr)?;
            let from = self.base_for(dirfd, path)?;
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Stat, entry.number());
            Ok((entry.kind(), entry.mode()))
        })();
        match result {
            Ok((kind, perm)) => access_answer(kind, perm, mode, self.layer.is_none()),
            Err(e) => -e,
        }
    }

    /// `statfs` of a path: the world's one file system, when the path exists.
    fn statfs(&mut self, path_addr: u64, buf: u64) -> i64 {
        let found = (|| -> Result<(), i64> {
            let path = self.path(path_addr)?;
            let from = self.base(flags::AT_FDCWD)?;
            let entry = self.lookup(from, path, Last::Follow)?;
            self.reads.record(Access::Stat, entry.number());
            Ok(())
        })();
        match found {
            Ok(()) => self.write_statfs(buf, false),
            Err(e) => -e,
        }
    }

    /// Writes `struct statfs` of the world's one file system at `buf`: the image, read
    /// only, when the world is sealed or the path takes no write (`read_only`); an overlay of it
    /// when the world has a layer.
    pub(crate) fn write_statfs(&mut self, buf: u64, read_only: bool) -> i64 {
        let sealed = self.layer.is_none() || read_only;
        let blocks = self.mem.image_span().map_or(0, |(lo, hi)| (hi - lo) / 4096);
        let Some(out) = self.mem.bytes_mut(buf, STATFS_SIZE) else {
            return -errno::EFAULT;
        };
        out.fill(0);
        put_u64(out, 0, if sealed { EROFS_MAGIC } else { OVERLAY_MAGIC }); // f_type
        put_u64(out, 8, 4096); // f_bsize
        put_u64(out, 16, blocks); // f_blocks
        put_u64(out, 64, 255); // f_namelen
        put_u64(out, 72, 4096); // f_frsize
        put_u64(out, 80, if sealed { ST_RDONLY } else { 0 }); // f_flags
        0
    }

    /// Writes `struct stat` for `entry` at `buf`.
    fn write_stat(&mut self, entry: &Entry<'a>, buf: u64) -> i64 {
        let out = match self.mem.bytes_mut(buf, STAT_SIZE) {
            Some(out) => out,
            None => return -errno::EFAULT,
        };
        let kind_bits = layer::kind_bits(entry.kind());
        let (secs, nanos) = entry.modified();
        out.fill(0);
        put_u64(out, 0, 1); // st_dev: one device, the image's
        put_u64(out, 8, entry.number() as u64); // st_ino: the entry number
        put_u32(out, 16, kind_bits | (entry.mode() & 0o7777)); // st_mode
        put_u32(out, 20, 1); // st_nlink
        put_u64(out, 48, entry.size()); // st_size
        put_u32(out, 56, 4096); // st_blksize
        put_u64(out, 64, entry.size().div_ceil(512)); // st_blocks
        // The image keeps one time, the modification time, and gives it for all three.
        for at in [72, 88, 104] {
            put_u64(out, at, secs as u64);
            put_u64(out, at + 8, nanos as u64);
        }
        0
    }
}

/// The access mode and status flags `F_GETFL` gives for an open `slot`, but `O_NONBLOCK`:
/// `O_RDONLY` (0), `O_WRONLY` (1) or `O_RDWR` (2) in the low bits.
pub(crate) fn access_mode(slot: &Slot) -> u64 {
    match *slot {
        Slot::File { .. } | Slot::Proc { .. } => 0,
        Slot::Device { .. } => 2,
        Slot::Folder { .. } => flags::DIRECTORY,
        Slot::Stream(n) => u64::from(n != 0),
        Slot::Pipe { read, write, .. } => match (read, write) {
            (true, true) => 2,
            (_, write) => u64::from(write),
        },
        Slot::Socket { .. }
        | Slot::Link { .. }
        | Slot::Event(_)
        | Slot::Epoll(_)
        | Slot::Pty { .. } => 2,
        Slot::Inotify(_) => 0,
        Slot::Node {
            read,
            write,
            append,
            folder,
            ..
        } => {
            let mode = match (read, write) {
                (_, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
            };
            let append = if append { flags::APPEND } else { 0 };
            let folder = if folder { flags::DIRECTORY } else { 0 };
            mode | append | folder
        }
    }
}

/// `faccessat`'s answer for a path of `kind` with permission bits `perm`, to `mode` (`R_OK` 4,
/// `W_OK` 2, `X_OK` 1), for uid 0. A write to a sealed world is `EROFS`.
pub(crate) fn access_answer(kind: Kind, perm: u32, mode: u64, sealed: bool) -> i64 {
    if mode & 2 != 0 && sealed {
        return -errno::EROFS;
    }
    if mode & 1 != 0 && kind != Kind::Folder && perm & 0o111 == 0 {
        return -errno::EACCES;
    }
    0
}

const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_DUPFD_CLOEXEC: u64 = 1030;
/// The close-on-exec bit of `F_GETFD` and `F_SETFD`.
const FD_CLOEXEC: u64 = 1;

/// `struct statfs` on aarch64: eleven 8-byte fields, then four spare.
const STATFS_SIZE: usize = 120;
/// The file system type of a sealed world: Linux's EROFS, a read-only image.
const EROFS_MAGIC: u64 = 0xE0F5_E1E2;
/// The file system type of a world with a layer: Linux's overlay.
const OVERLAY_MAGIC: u64 = 0x794C_7630;
/// `ST_RDONLY`.
const ST_RDONLY: u64 = 1;

/// The length of a `linux_dirent64` record for a name of `name_len` bytes.
pub fn dirent_len(name_len: usize) -> usize {
    (19 + name_len + 1 + 7) & !7
}

fn write_dirent(out: &mut [u8], ino: u64, position: u64, name: &[u8], kind: Kind, len: usize) {
    write_dirent_kind(out, ino, position, name, layer::d_type(kind), len);
}

fn write_dirent_kind(out: &mut [u8], ino: u64, position: u64, name: &[u8], d_type: u8, len: usize) {
    put_u64(out, 0, ino);
    // d_off is the position of the record after this one.
    put_u64(out, 8, position + 1);
    out[16..18].copy_from_slice(&(len as u16).to_le_bytes());
    out[18] = d_type;
    out[19..19 + name.len()].copy_from_slice(name);
    out[19 + name.len()..len].fill(0);
}

fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

/// A guest memory over two byte slices: the program's memory, writable, and the image,
/// read-only, each at its own guest address. For hosts and tests; the guest has its own,
/// over the addresses it maps.
pub struct SliceMemory<'m> {
    program_base: u64,
    program: &'m mut [u8],
    image_base: u64,
    image: &'m [u8],
    /// The pipes' buffers, when the test gives them.
    pipes: Option<&'m mut [u8]>,
    /// The pipes' change counters.
    words: [u32; WAIT_WORDS],
    /// The address spaces made, as names: every one is this memory, so a test sees which space a
    /// process runs, not what it holds. Bit `id` is set while space `id` exists.
    spaces: u128,
    /// The space the last `enter_space` named.
    entered: u32,
    /// How many spaces `fork_space` made.
    forked: u32,
    /// How many times `enter_space` was called.
    entries: u32,
    /// The pipes' 2 MiB blocks backed, a bit each.
    pipe_blocks: u32,
    /// The records of the address spaces, when the test gives them.
    records: Option<&'m mut [Heap]>,
    /// How many times the sentry asked for them.
    records_asked: u32,
    /// inotify's watches and queues, when the test gives them.
    watches: Option<&'m mut [u8]>,
    /// How many times `map_image` named the image's pages.
    image_maps: u32,
}

/// Where a [`SliceMemory`] says the wait words are: the address the guest keeps them at.
pub const SLICE_WAIT_WORDS: u64 = 0x4010_6000;

impl<'m> SliceMemory<'m> {
    /// `program` at guest address `program_base`, and `image` at `image_base`.
    pub fn new(
        program_base: u64,
        program: &'m mut [u8],
        image_base: u64,
        image: &'m [u8],
    ) -> SliceMemory<'m> {
        SliceMemory {
            program_base,
            program,
            image_base,
            image,
            pipes: None,
            words: [0; WAIT_WORDS],
            spaces: 1,
            entered: 0,
            forked: 0,
            entries: 0,
            pipe_blocks: 0,
            records: None,
            records_asked: 0,
            watches: None,
            image_maps: 0,
        }
    }

    /// How many times a file mapping named the image's pages rather than copying them.
    pub fn image_maps(&self) -> u32 {
        self.image_maps
    }

    /// How many address spaces `fork_space` made.
    pub fn forked(&self) -> u32 {
        self.forked
    }

    /// How many times a processor was told to run another space.
    pub fn entries(&self) -> u32 {
        self.entries
    }

    /// How many times the sentry asked for the records of the address spaces.
    pub fn records_asked(&self) -> u32 {
        self.records_asked
    }

    /// The address spaces that exist, a bit each by name: space 0 is the first.
    pub fn spaces(&self) -> u128 {
        self.spaces
    }

    /// The space the last `execve` that needed one moved to.
    pub fn entered(&self) -> u32 {
        self.entered
    }

    /// The same memory with `buffers`, at least [`PIPES`] × [`PIPE_SIZE`] bytes, for the pipes'
    /// bytes. Without them `pipe2` is `ENOMEM`.
    pub fn with_pipes(mut self, buffers: &'m mut [u8]) -> SliceMemory<'m> {
        self.pipes = (buffers.len() >= PIPES * PIPE_SIZE).then_some(buffers);
        self
    }

    /// With the records of the address spaces, [`MAX_PROCS`] of them or more: without them a
    /// world has one space.
    pub fn with_records(mut self, records: &'m mut [Heap]) -> SliceMemory<'m> {
        self.records = Some(records);
        self
    }

    /// Gives inotify's watches and queues, [`INOTIFY_AREA`] zeroed bytes or more.
    pub fn with_watch_area(mut self, area: &'m mut [u8]) -> SliceMemory<'m> {
        self.watches = Some(area);
        self
    }

    /// The pipes' 2 MiB blocks backed, a bit each, block `n` holding the buffers of pipes
    /// `n * PIPES_PER_BLOCK` on.
    pub fn pipe_blocks(&self) -> u32 {
        self.pipe_blocks
    }

    /// Wait word `word`: pipe `word`'s change counter, or process `word - PIPES`'s.
    pub fn wait_word(&self, word: usize) -> u32 {
        self.words[word]
    }

    /// The program's memory, as the run leaves it.
    pub fn program(&self) -> &[u8] {
        self.program
    }
}

/// The bytes at guest address `addr`, `len` long, if they lie in a slice that starts at `base`.
fn window(bytes: &[u8], base: u64, addr: u64, len: usize) -> Option<&[u8]> {
    let at = addr.checked_sub(base)? as usize;
    bytes.get(at..at.checked_add(len)?)
}

impl Memory for SliceMemory<'_> {
    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
        window(self.program, self.program_base, addr, len)
            .or_else(|| window(self.image, self.image_base, addr, len))
    }

    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
        let at = addr.checked_sub(self.program_base)? as usize;
        self.program.get_mut(at..at.checked_add(len)?)
    }

    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        let at = (bytes.as_ptr() as usize).checked_sub(self.image.as_ptr() as usize)?;
        (at + bytes.len() <= self.image.len()).then_some(self.image_base + at as u64)
    }

    fn image_span(&self) -> Option<(u64, u64)> {
        Some((self.image_base, self.image_base + self.image.len() as u64))
    }

    /// A slice cannot name pages, so the image's bytes are copied into the program's slice; the
    /// count says the sentry asked.
    fn map_image(&mut self, addr: u64, image_addr: u64, len: u64) -> Option<()> {
        let from = image_addr.checked_sub(self.image_base)? as usize;
        let bytes = self.image.get(from..from.checked_add(len as usize)?)?;
        let at = addr.checked_sub(self.program_base)? as usize;
        self.program
            .get_mut(at..at.checked_add(len as usize)?)?
            .copy_from_slice(bytes);
        self.image_maps += 1;
        Some(())
    }

    /// The program's slice, all of it free: a slice keeps no count of its use.
    fn measure_ram(&self) -> Option<Ram> {
        let total = self.program.len() as u64;
        Some(Ram { total, free: total })
    }

    fn back_pipe(&mut self, pipe: usize) -> bool {
        if self.pipes.is_none() || pipe >= PIPES {
            return false;
        }
        self.pipe_blocks |= 1 << (pipe / PIPES_PER_BLOCK);
        true
    }

    fn pipe_copy(
        &mut self,
        pipe: usize,
        at: usize,
        addr: u64,
        len: usize,
        into_pipe: bool,
    ) -> Option<()> {
        let start = addr.checked_sub(self.program_base)? as usize;
        let program = self.program.get_mut(start..start.checked_add(len)?)?;
        let from = pipe.checked_mul(PIPE_SIZE)?.checked_add(at)?;
        if at + len > PIPE_SIZE || pipe >= PIPES {
            return None;
        }
        let buffer = self.pipes.as_deref_mut()?.get_mut(from..from + len)?;
        if into_pipe {
            buffer.copy_from_slice(program);
        } else {
            program.copy_from_slice(buffer);
        }
        Some(())
    }

    fn set_wait_word(&mut self, word: usize, value: u32) -> u64 {
        self.words[word] = value;
        SLICE_WAIT_WORDS + 4 * word as u64
    }

    fn new_space(&mut self) -> Option<u32> {
        let id = (!self.spaces).trailing_zeros();
        if id as usize > MAX_PROCS {
            return None;
        }
        self.spaces |= 1 << id;
        Some(id)
    }

    fn space_records(&mut self) -> Option<&mut [Heap]> {
        self.records_asked += 1;
        self.records.as_deref_mut()
    }

    fn watch_area(&mut self) -> Option<&mut [u8]> {
        self.watches
            .as_deref_mut()
            .filter(|a| a.len() >= INOTIFY_AREA)
            .map(|a| &mut a[..INOTIFY_AREA])
    }

    fn fork_space(&mut self) -> Option<u32> {
        let id = self.new_space()?;
        self.forked += 1;
        Some(id)
    }

    fn enter_space(&mut self, id: u32) {
        self.entered = id;
        self.entries += 1;
    }

    fn drop_space(&mut self, id: u32) {
        self.spaces &= !(1 << id);
    }
}
