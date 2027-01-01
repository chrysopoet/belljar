//! The file calls of poet-vm's sentry, answered from a `poet-vm-image` snapshot, with no
//! hypervisor.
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

use core::sync::atomic::{AtomicU64, Ordering};

use poet_vm_image::{Access, Entry, Image, Kind, Number, ReadSet};

mod abi;
pub mod caps;
pub mod counts;
mod cwd;
mod device;
mod dispatch;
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
mod memory;
mod pipe;
pub mod pool;
mod proc;
mod process;
mod procfs;
mod pty;
pub mod read_only;
mod sealed;
mod selfinfo;
mod shared;
pub mod signal;
mod socket;
pub mod terminal;
pub mod thread;
mod timer;
mod unix;

pub(crate) use abi::flags;
pub use abi::{errno, nr};
pub use device::Device;
pub use event::{EPOLL_ENTRIES, EPOLL_SETS, EVENTFDS};
pub use exec::{ExecStart, SCRIPT_REWRITES, script};
pub use heap::Heap;
pub use inotify::{INOTIFY_AREA, INOTIFY_INSTANCES, INOTIFY_QUEUE, INOTIFY_WATCHES};
pub use layer::{LayerZone, MAX_WRITE, layer_errno};
pub use lock::{LOCK_WORD, LOCKS};
pub use memory::{Memory, Ram, SLICE_WAIT_WORDS, SliceMemory};
pub use pipe::{PIPE_BUF, PIPE_SIZE, PIPES, PIPES_PER_BLOCK};
pub use pool::{Pool, Release, Taken};
pub use proc::{MAX_PROCS, Processes, WAIT_WORDS};
pub use process::PID;
pub use sealed::dirent_len;
pub(crate) use sealed::{
    STATFS_SIZE, access_answer, access_mode, put_u32, put_u64, write_dirent_kind,
};
pub use signal::{Delivery, Regs};
pub use thread::{MAX_THREADS, NewThread, ThreadExit, Wait, Wake};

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
pub(crate) enum Slot {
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

pub(crate) struct Listing<'a> {
    pub(crate) folder: Number,
    pub(crate) prefix: &'a [u8],
    pub(crate) children: poet_vm_image::Children<'a>,
    pub(crate) skip: usize,
}

impl<'a> Listing<'a> {
    pub(crate) fn candidate(&mut self, from: Number) -> Option<Entry<'a>> {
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
}
