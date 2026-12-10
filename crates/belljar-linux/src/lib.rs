//! The file calls of belljar's sentry, answered from a carboy image, with no hypervisor.
//!
//! The sentry runs in the guest, at the guest's kernel privilege, and this crate is its logic:
//! given a system call, it answers from the image or from its own state, or says that the call
//! must go to the host. It is `no_std` and allocates nothing, so the same code runs in the guest
//! (`belljar-sentry`) and in the tests on every system, with a fake guest memory
//! (`belljar-testkit`).
//!
//! The calls answered here: `openat`, `close`, `read`, `lseek`, `getdents64`, `fstat` and
//! `newfstatat`. A `write` to descriptor 1 or 2 and `exit_group` are forwarded to the host. Any
//! other call is forwarded too, and the host refuses the run with its number: nothing answers it
//! with a guess.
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
//! }
//! # }
//! ```

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

use carboy::{Access, Entry, Image, Kind, Last, Number, ReadSet, Stop};

pub mod heap;
pub use heap::{Heap, Release};

/// Linux system call numbers for aarch64 (the generic table).
pub mod nr {
    /// `getcwd`.
    pub const GETCWD: u64 = 17;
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
        let value = match nr {
            nr::OPENAT => self.openat(args[0], args[1], args[2]),
            nr::CLOSE => self.close(args[0]),
            nr::READ => self.read(args[0], args[1], args[2]),
            nr::LSEEK => self.lseek(args[0], args[1] as i64, args[2]),
            nr::GETDENTS64 => self.getdents(args[0], args[1], args[2]),
            nr::FSTAT => self.fstat(args[0], args[1]),
            nr::BRK => self.heap_brk(args[0]),
            nr::MMAP => self.heap_mmap(args[1], args[2], args[3], args[4]),
            nr::MUNMAP => self.heap.munmap(args[0], args[1], self.now),
            nr::MPROTECT => self.heap.mprotect(args[0], args[1], args[2]),
            nr::MADVISE => self.heap_madvise(args[0], args[1], args[2]),
            nr::NEWFSTATAT => self.newfstatat(args[0], args[1], args[2], args[3]),
            nr::WRITE => match args[0] {
                1 | 2 => return Step::Forward { nr, args },
                _ => -errno::EBADF,
            },
            // Anything else, and the program's end, goes to the host, which refuses an unknown call.
            _ => return Step::Forward { nr, args },
        };
        Step::Return(value)
    }

    fn heap_brk(&mut self, addr: u64) -> i64 {
        self.heap.brk(&mut self.mem, addr, self.now) as i64
    }

    fn heap_mmap(&mut self, len: u64, prot: u64, flags: u64, fd: u64) -> i64 {
        // The descriptor of an anonymous mapping is -1; any other is a file, refused by `Heap`.
        if fd as i64 != -1 && flags & heap::map::ANONYMOUS == 0 {
            return -errno::ENODEV;
        }
        match self.heap.mmap(&mut self.mem, len, prot, flags) {
            Ok(addr) => addr as i64,
            Err(e) => -e,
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
            Err(Stop::NotFound { .. }) | Err(Stop::AboveRoot) => Err(errno::ENOENT),
            Err(Stop::NotAFolder { .. }) => Err(errno::ENOTDIR),
            Err(Stop::Loop) => Err(errno::ELOOP),
            // A link whose target leaves the image: no other zone exists in this step.
            Err(Stop::Leaves { .. }) => Err(errno::ENOENT),
            Err(Stop::Damaged(_)) => Err(errno::EIO),
        }
    }

    /// The folder `dirfd` names, or the root for `AT_FDCWD`.
    fn base(&self, dirfd: u64) -> Result<Number, i64> {
        if dirfd == flags::AT_FDCWD {
            return Ok(self.root);
        }
        match self.slot(dirfd)? {
            Slot::Folder { number, .. } => Ok(number),
            Slot::File { .. } => Err(errno::ENOTDIR),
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
        let start = usize::try_from(*offset)
            .unwrap_or(usize::MAX)
            .min(data.len());
        let n = (data.len() - start).min(usize::try_from(count).unwrap_or(usize::MAX));
        // Only the bytes copied must be the program's: a read at the end of the file touches none.
        let Some(out) = self.mem.bytes_mut(buf, n) else {
            return -errno::EFAULT;
        };
        out.copy_from_slice(&data[start..start + n]);
        *offset += n as u64;
        self.reads.record(Access::Read, *number);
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
        let (number, mut position) = match self.fds.get(fd as usize) {
            Some(Some(Slot::Folder { number, position })) => (*number, *position),
            Some(Some(Slot::File { .. })) => return -errno::ENOTDIR,
            _ => return -errno::EBADF,
        };
        let count = count as usize;
        let parent_of_root = self.root;
        let image = self.image;
        let folder = match image.entry(number) {
            Ok(e) => e,
            Err(_) => return -errno::EIO,
        };
        let mut children = match image.list(&folder) {
            Ok(c) => c,
            Err(_) => return -errno::EIO,
        };
        // The children before this position were given by earlier calls.
        let mut skip = position.saturating_sub(2) as usize;
        let Some(out) = self.mem.bytes_mut(buf, count) else {
            return -errno::EFAULT;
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
        if let Some(Some(Slot::Folder { position: p, .. })) = self.fds.get_mut(fd as usize) {
            *p = position;
        }
        match outcome {
            Ok(()) => written as i64,
            Err(e) => -e,
        }
    }

    fn fstat(&mut self, fd: u64, buf: u64) -> i64 {
        let number = match self.slot(fd) {
            Ok(Slot::File { number, .. }) | Ok(Slot::Folder { number, .. }) => number,
            Err(e) => return -e,
        };
        match self.entry(number) {
            Ok(entry) => self.write_stat(&entry, buf),
            Err(e) => -e,
        }
    }

    fn newfstatat(&mut self, dirfd: u64, path_addr: u64, buf: u64, at_flags: u64) -> i64 {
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
}
