//! The file calls of belljar's sentry, answered from a carboy image, with no hypervisor.
//!
//! The sentry runs in the guest, at the guest's kernel privilege, and this crate is its logic:
//! given a system call, it answers from the image or from its own state, or says that the call
//! must go to the host. It is `no_std` and allocates nothing, so the same code runs in the guest
//! (`belljar-sentry`) and in the tests on every system, with a fake guest memory
//! (`belljar-testkit`).
//!
//! The calls answered here: `openat`, `close`, `read`, `pread64`, `lseek`, `getdents64`, `fstat`,
//! `newfstatat` and `readlinkat`. A world with a layer (ADR 0023, the `layer` module) also
//! answers the writes: `write` and `pwrite64` to a file, `ftruncate`, `mkdirat`, `unlinkat`,
//! `renameat`, `renameat2`, `symlinkat`, `fchmod`, `fchmodat`, `utimensat`, `fsync` and
//! `fdatasync`; a world without one answers them with `EROFS`. A `write` to descriptor 1 or 2 and
//! `exit_group` are forwarded to the host. Any other call is forwarded too, and the host refuses
//! the run with its number: nothing answers it with a guess.
//!
//! # Start here
//!
//! ```
//! # use belljar_linux::{Sentry, Step, Memory};
//! # fn demo(image: carboy::Image<'_>, mem: impl Memory, reads: carboy::ReadSet<'_>) {
//! let mut sentry = Sentry::new(image, mem, reads);
//! match sentry.syscall(56 /* openat */, [u64::MAX - 99, 0, 0, 0, 0, 0]) {
//!     Step::Return(value) => { let _ = value; }
//!     Step::Forward { nr, args } => { let _ = (nr, args); }
//!     Step::Spill { first, count } => { let _ = (first, count); }
//! }
//! # }
//! ```

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

use carboy::{Access, Entry, Image, Kind, Last, Number, ReadSet, Stop};

mod filemap;
pub mod heap;
pub mod layer;
pub use heap::{Heap, Release};
use layer::Flow;
pub use layer::{LayerZone, MAX_WRITE, layer_errno};

/// Linux system call numbers for aarch64 (the generic table).
pub mod nr {
    /// `getcwd`.
    pub const GETCWD: u64 = 17;
    /// `mkdirat`.
    pub const MKDIRAT: u64 = 34;
    /// `unlinkat`.
    pub const UNLINKAT: u64 = 35;
    /// `symlinkat`.
    pub const SYMLINKAT: u64 = 36;
    /// `renameat`.
    pub const RENAMEAT: u64 = 38;
    /// `ftruncate`.
    pub const FTRUNCATE: u64 = 46;
    /// `fchmod`.
    pub const FCHMOD: u64 = 52;
    /// `fchmodat`.
    pub const FCHMODAT: u64 = 53;
    /// `pread64`.
    pub const PREAD64: u64 = 67;
    /// `pwrite64`.
    pub const PWRITE64: u64 = 68;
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
    /// `brk`.
    pub const BRK: u64 = 214;
    /// `mmap`.
    pub const MMAP: u64 = 222;
    /// `mprotect`.
    pub const MPROTECT: u64 = 226;
    /// `madvise`.
    pub const MADVISE: u64 = 233;
}

/// Linux error numbers, returned negated.
pub mod errno {
    /// No such file or directory.
    pub const ENOENT: i64 = 2;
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
    /// Bad descriptor for the directory: the folder is not one the descriptor names.
    pub const EBADFD: i64 = 77;
}

/// `openat` flags, from Linux's `fcntl.h`.
mod flags {
    pub const ACCMODE: u64 = 3;
    pub const CREAT: u64 = 0o100;
    pub const TRUNC: u64 = 0o1000;
    pub const APPEND: u64 = 0o2000;
    pub const DIRECTORY: u64 = 0o200000;
    /// `AT_FDCWD`, as the program passes it: -100 as a 64-bit value.
    pub const AT_FDCWD: u64 = (-100i64) as u64;
    /// `AT_SYMLINK_NOFOLLOW` for `newfstatat`.
    pub const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
    /// `AT_EMPTY_PATH`: an empty path names the descriptor itself, as glibc's `fstat` passes it.
    pub const AT_EMPTY_PATH: u64 = 0x1000;
    pub const SEEK_SET: u64 = 0;
    pub const SEEK_CUR: u64 = 1;
    pub const SEEK_END: u64 = 2;
}

/// The longest path a program may pass, with its NUL (Linux's `PATH_MAX`).
pub const PATH_MAX: usize = 4096;
/// Descriptors a program may hold open at once.
pub const FDS: usize = 64;
/// The size of `struct stat` on aarch64.
pub const STAT_SIZE: usize = 128;
/// The first descriptor a program's `openat` returns: 0, 1 and 2 are the standard streams.
const FIRST_FD: usize = 3;

/// The guest's memory as the sentry sees it. An implementation gives `None` for a range that is
/// not mapped, and refuses a write into the image.
pub trait Memory {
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
    /// file points there (ADR 0026). The default knows no image, so every mapping is a copy.
    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        let _ = bytes;
        None
    }
    /// The image's guest range, start and end, if the memory has one.
    fn image_span(&self) -> Option<(u64, u64)> {
        None
    }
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
    /// The layer asks the host to spill these data pages to its file (ADR 0023). Nothing changed:
    /// once the host has spilled them, the caller makes the same call again.
    Spill {
        /// The first data page.
        first: u32,
        /// How many.
        count: u32,
    },
}

/// An open descriptor. Small and `Copy`, so opening and closing one moves a few words: a file
/// keeps its bytes, borrowed from the image, so a read copies with no lookup.
#[derive(Clone, Copy)]
enum Slot<'a> {
    File {
        number: Number,
        /// The file's bytes in the image.
        data: &'a [u8],
        offset: u64,
    },
    Folder {
        number: Number,
        /// 0 for `.`, 1 for `..`, 2 and on for the children, in the order the image lists them.
        position: u64,
    },
    /// A file or folder of a world with a layer, named by its path (ADR 0023). The path is in the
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
        /// A file's offset, or a folder's position as in `Folder`.
        offset: u64,
        /// The image's bytes of the file, used while the layer has had no change.
        image_data: Option<&'a [u8]>,
    },
}

/// The sentry's state for one world: the image, the descriptors and the read set.
pub struct Sentry<'a, M: Memory> {
    image: Image<'a>,
    mem: M,
    reads: ReadSet<'a>,
    fds: [Option<Slot<'a>>; FDS],
    root: Number,
    heap: Heap,
    /// The guest counter at the call being answered, for the heap's hold times.
    now: u64,
    /// The layer the program writes, if the world has one (ADR 0023).
    layer: Option<LayerZone<'a>>,
    /// The changes made to the layer in this world.
    changes: u64,
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// A sentry over `image`, with the program's memory `mem` and the read set `reads`.
    pub fn new(image: Image<'a>, mem: M, reads: ReadSet<'a>) -> Sentry<'a, M> {
        let root = image.root().map(|e| e.number()).unwrap_or(0);
        Sentry {
            image,
            mem,
            reads,
            fds: [None; FDS],
            root,
            heap: Heap::EMPTY,
            now: 0,
            layer: None,
            changes: 0,
        }
    }

    /// Gives the sentry its arena (ADR 0010). Until then, every call that needs memory is `ENOMEM`.
    pub fn with_heap(mut self, heap: Heap) -> Sentry<'a, M> {
        self.heap = heap;
        self
    }

    /// Sets the guest counter at the call that is about to be answered. The heap's hold times are
    /// counted from it.
    pub fn at(&mut self, now: u64) {
        self.now = now;
    }

    /// The next block of the arena to give back to the host, if one is due (ADR 0010). The caller
    /// asks the host for each in turn, after the call that freed it.
    pub fn release_due(&mut self) -> Option<Release> {
        self.heap.release_due(self.now)
    }

    /// The read set, as the run leaves it.
    pub fn reads(&self) -> &ReadSet<'a> {
        &self.reads
    }

    /// The guest's memory, as the run leaves it.
    pub fn memory(&self) -> &M {
        &self.mem
    }

    /// Answers one system call from the program.
    pub fn syscall(&mut self, nr: u64, args: [u64; 6]) -> Step {
        if self.layer.is_some() {
            if let Some(step) = self.layer_call(nr, args) {
                return step;
            }
        }
        let value = match nr {
            nr::OPENAT => self.openat(args[0], args[1], args[2]),
            nr::CLOSE => self.close(args[0]),
            nr::READ => self.read(args[0], args[1], args[2]),
            nr::LSEEK => self.lseek(args[0], args[1] as i64, args[2]),
            nr::GETDENTS64 => self.getdents(args[0], args[1], args[2]),
            nr::FSTAT => self.fstat(args[0], args[1]),
            nr::BRK => self.heap_brk(args[0]),
            nr::MMAP => self.heap_mmap(args[1], args[2], args[3], args[4], args[5]),
            nr::MUNMAP if self.in_image(args[0], args[1]) => self.image_range_call(args[0]),
            nr::MUNMAP => self.heap.munmap(args[0], args[1], self.now),
            nr::MPROTECT if self.in_image(args[0], args[1]) => match args[2] & heap::prot::WRITE {
                0 => self.image_range_call(args[0]),
                _ => -errno::ENOSYS,
            },
            nr::MPROTECT => self.heap.mprotect(args[0], args[1], args[2]),
            nr::MADVISE if self.in_image(args[0], args[1]) => self.image_range_call(args[0]),
            nr::MADVISE => self.heap_madvise(args[0], args[1], args[2]),
            nr::NEWFSTATAT => self.newfstatat(args[0], args[1], args[2], args[3]),
            nr::PREAD64 => self.pread(args[0], args[1], args[2], args[3]),
            nr::READLINKAT => self.readlinkat(args[0], args[1], args[2], args[3]),
            nr::WRITE | nr::PWRITE64 => match args[0] {
                1 | 2 if nr == nr::WRITE => return Step::Forward { nr, args },
                fd if self.slot(fd).is_ok() => -errno::EBADF,
                _ => -errno::EBADF,
            },
            // A world without a layer is sealed: every change is refused.
            nr::MKDIRAT
            | nr::UNLINKAT
            | nr::SYMLINKAT
            | nr::RENAMEAT
            | nr::RENAMEAT2
            | nr::FTRUNCATE
            | nr::FCHMOD
            | nr::FCHMODAT
            | nr::UTIMENSAT => -errno::EROFS,
            nr::FSYNC | nr::FDATASYNC => match self.slot(args[0]) {
                Ok(_) => 0,
                Err(e) => -e,
            },
            // Anything else, and the program's end, goes to the host, which refuses an unknown call.
            _ => return Step::Forward { nr, args },
        };
        Step::Return(value)
    }

    /// Answers a call of a world with a layer, or gives `None` for a call the layer does not
    /// change: the memory calls and the writes to descriptors 1 and 2.
    fn layer_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        // While the layer has no change, it shows the image alone: the reads take the sealed
        // world's paths, by number, and only a change moves the world to paths (ADR 0023).
        if self.changes == 0 {
            let read_only =
                a[2] & (flags::ACCMODE | flags::CREAT | flags::TRUNC | flags::APPEND) == 0;
            let r = match nr {
                nr::OPENAT if read_only => Some(self.l_open_image(a[0], a[1], a[2])),
                nr::NEWFSTATAT => Some(self.newfstatat(a[0], a[1], a[2], a[3])),
                nr::FSTAT => Some(self.fstat(a[0], a[1])),
                nr::READLINKAT => Some(self.readlinkat(a[0], a[1], a[2], a[3])),
                nr::GETDENTS64 => Some(self.l_getdents_image(a[0], a[1], a[2])),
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
            nr::WRITE if a[0] == 1 || a[0] == 2 => return None,
            nr::WRITE => self.write_node(a[0], a[1], a[2], None),
            nr::PWRITE64 if (a[3] as i64) < 0 => Err(Flow::Err(errno::EINVAL)),
            nr::PWRITE64 => self.write_node(a[0], a[1], a[2], Some(a[3])),
            nr::LSEEK => Ok(self.l_lseek(a[0], a[1] as i64, a[2])),
            nr::GETDENTS64 => Ok(self.l_getdents(a[0], a[1], a[2])),
            nr::FSTAT => Ok(self.l_fstat(a[0], a[1])),
            nr::NEWFSTATAT if a[3] & flags::AT_EMPTY_PATH != 0 && self.is_empty_path(a[1]) => {
                Ok(self.l_fstat(a[0], a[2]))
            }
            nr::NEWFSTATAT => Ok(self.l_newfstatat(a[0], a[1], a[2], a[3])),
            nr::READLINKAT => Ok(self.l_readlinkat(a[0], a[1], a[2], a[3])),
            nr::MKDIRAT => self.l_mkdirat(a[0], a[1], a[2]),
            nr::UNLINKAT => self.l_unlinkat(a[0], a[1], a[2]),
            nr::RENAMEAT => self.l_renameat2(a[0], a[1], a[2], a[3], 0),
            nr::RENAMEAT2 => self.l_renameat2(a[0], a[1], a[2], a[3], a[4]),
            nr::SYMLINKAT => self.l_symlinkat(a[0], a[1], a[2]),
            nr::FTRUNCATE => self.l_ftruncate(a[0], a[1]),
            nr::FCHMOD => self.l_fchmod(a[0], a[1]),
            nr::FCHMODAT => self.l_fchmodat(a[0], a[1], a[2]),
            nr::UTIMENSAT => self.l_utimensat(a[0], a[1], a[2], a[3]),
            nr::FSYNC | nr::FDATASYNC => self.slot(a[0]).map(|_| 0).map_err(Flow::Err),
            _ => return None,
        };
        Some(match r {
            Ok(v) => Step::Return(v),
            Err(Flow::Err(e)) => Step::Return(-e),
            Err(Flow::Spill { first, count }) => Step::Spill { first, count },
        })
    }

    /// Whether the program's string at `addr` is empty.
    fn is_empty_path(&self, addr: u64) -> bool {
        self.mem.bytes(addr, 1).is_some_and(|b| b[0] == 0)
    }

    fn heap_brk(&mut self, addr: u64) -> i64 {
        self.heap.brk(&mut self.mem, addr, self.now) as i64
    }

    fn heap_mmap(&mut self, len: u64, prot: u64, flags: u64, fd: u64, offset: u64) -> i64 {
        // A mapping that is not anonymous maps the file `fd` (ADR 0026).
        if flags & heap::map::ANONYMOUS == 0 {
            return self
                .file_mmap(len, prot, flags, fd, offset)
                .map_or_else(|e| -e, |addr| addr as i64);
        }
        match self.heap.mmap(&mut self.mem, len, prot, flags) {
            Ok(addr) => addr as i64,
            Err(e) => -e,
        }
    }

    /// `munmap`, `mprotect` to read-only and `madvise` on the image's range: the image's pages do
    /// not change, so there is nothing to do but check the address (ADR 0026).
    fn image_range_call(&self, addr: u64) -> i64 {
        if addr % heap::PAGE != 0 {
            -errno::EINVAL
        } else {
            0
        }
    }

    fn heap_madvise(&mut self, addr: u64, len: u64, advice: u64) -> i64 {
        self.heap.madvise(&mut self.mem, addr, len, advice)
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
        match carboy::resolve(&self.image, from, path, last, Some(&self.reads)) {
            Ok(entry) => Ok(entry),
            Err(Stop::NotFound { .. }) => Err(errno::ENOENT),
            // `..` at the root stays at the root, as on Linux: resolved again by name.
            Err(Stop::AboveRoot) => self.lookup_by_name(from, path, last),
            Err(Stop::NotAFolder { .. }) => Err(errno::ENOTDIR),
            Err(Stop::Loop) => Err(errno::ELOOP),
            // An absolute target: the world's root is the image's, so the path is resolved
            // again from it, by name (ADR 0023, decision 7).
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

    /// The folder `dirfd` names, or the root for `AT_FDCWD`.
    fn base(&self, dirfd: u64) -> Result<Number, i64> {
        if dirfd == flags::AT_FDCWD {
            return Ok(self.root);
        }
        match self.slot(dirfd)? {
            Slot::Folder { number, .. } => Ok(number),
            // While the layer has no change, its folders are the image's.
            Slot::Node {
                folder: true,
                number,
                ..
            } if self.changes == 0 => Ok(number),
            Slot::File { .. } | Slot::Node { .. } => Err(errno::ENOTDIR),
        }
    }

    fn slot(&self, fd: u64) -> Result<Slot<'a>, i64> {
        self.fds
            .get(fd as usize)
            .copied()
            .flatten()
            .ok_or(errno::EBADF)
    }

    /// The entry a number names, borrowed from the image.
    fn entry(&self, number: Number) -> Result<Entry<'a>, i64> {
        self.image.entry(number).map_err(|_| errno::EIO)
    }

    fn openat(&mut self, dirfd: u64, path_addr: u64, open_flags: u64) -> i64 {
        if open_flags & (flags::CREAT | flags::TRUNC | flags::APPEND) != 0
            || open_flags & flags::ACCMODE != 0
        {
            return -errno::EROFS;
        }
        let result = (|| {
            let path = self.path(path_addr)?;
            let from = self.base(dirfd)?;
            let entry = self.lookup(from, path, Last::Follow)?;
            let number = entry.number();
            self.reads.record(Access::Open, number);
            let slot = match entry.kind() {
                Kind::Folder => Slot::Folder {
                    number,
                    position: 0,
                },
                _ if open_flags & flags::DIRECTORY != 0 => return Err(errno::ENOTDIR),
                _ => Slot::File {
                    number,
                    data: self.image.content(&entry).map_err(|_| errno::EIO)?,
                    offset: 0,
                },
            };
            let fd = self.fds[FIRST_FD..]
                .iter()
                .position(|s| s.is_none())
                .ok_or(errno::EMFILE)?
                + FIRST_FD;
            Ok((fd, slot))
        })();
        match result {
            Ok((fd, slot)) => {
                self.fds[fd] = Some(slot);
                fd as i64
            }
            Err(e) => -e,
        }
    }

    fn close(&mut self, fd: u64) -> i64 {
        match self.fds.get_mut(fd as usize) {
            Some(slot @ Some(_)) if fd as usize >= FIRST_FD => {
                *slot = None;
                0
            }
            _ => -errno::EBADF,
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
        let Some(Some(slot)) = self.fds.get_mut(fd as usize) else {
            return -errno::EBADF;
        };
        let Slot::File {
            number,
            data,
            offset,
        } = slot
        else {
            return -errno::EISDIR;
        };
        let from = at.unwrap_or(*offset);
        let start = usize::try_from(from).unwrap_or(usize::MAX).min(data.len());
        let n = (data.len() - start).min(usize::try_from(count).unwrap_or(usize::MAX));
        // Only the bytes copied must be the program's: a read at the end of the file touches none.
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&data[start..start + n]);
        if at.is_none() {
            *offset = from + n as u64;
        }
        self.reads.record(Access::Read, *number);
        n as i64
    }

    /// `readlinkat` of a sealed world: the target of a symlink in the image.
    fn readlinkat(&mut self, dirfd: u64, path_addr: u64, buf: u64, size: u64) -> i64 {
        if (size as i64) <= 0 {
            return -errno::EINVAL;
        }
        let result = (|| -> Result<&'a [u8], i64> {
            let path = self.path(path_addr)?;
            let from = self.base(dirfd)?;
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
        let Some(Some(slot)) = self.fds.get_mut(fd as usize) else {
            return -errno::EBADF;
        };
        let Slot::File {
            data,
            offset: current,
            ..
        } = slot
        else {
            return -errno::ESPIPE;
        };
        let current: &mut u64 = current;
        let base = match whence {
            flags::SEEK_SET => 0i64,
            flags::SEEK_CUR => *current as i64,
            flags::SEEK_END => data.len() as i64,
            _ => return -errno::EINVAL,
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
        let (number, position) = match self.fds.get(fd as usize) {
            Some(Some(Slot::Folder { number, position })) => (*number, *position),
            Some(Some(Slot::File { .. } | Slot::Node { .. })) => return -errno::ENOTDIR,
            _ => return -errno::EBADF,
        };
        let (answer, position) = self.list_image(number, position, buf, count);
        if let Some(Some(Slot::Folder { position: p, .. })) = self.fds.get_mut(fd as usize) {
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
            let from = self.base(dirfd)?;
            let entry = self.lookup(from, path, last)?;
            self.reads.record(Access::Stat, entry.number());
            Ok(entry)
        })();
        match result {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    /// Writes `struct stat` for `entry` at `buf`.
    fn write_stat(&mut self, entry: &Entry<'a>, buf: u64) -> i64 {
        let out = match self.mem.bytes_mut(buf, STAT_SIZE) {
            Some(out) => out,
            None => return -errno::EFAULT,
        };
        let kind_bits: u32 = match entry.kind() {
            Kind::File => 0o100000,
            Kind::Folder => 0o040000,
            Kind::Symlink => 0o120000,
        };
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

/// The length of a `linux_dirent64` record for a name of `name_len` bytes.
pub fn dirent_len(name_len: usize) -> usize {
    (19 + name_len + 1 + 7) & !7
}

fn write_dirent(out: &mut [u8], ino: u64, position: u64, name: &[u8], kind: Kind, len: usize) {
    let d_type: u8 = match kind {
        Kind::File => 8,
        Kind::Folder => 4,
        Kind::Symlink => 10,
    };
    write_dirent_kind(out, ino, position, name, d_type, len);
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
}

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
        }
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
}
