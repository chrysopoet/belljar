//! Top-level syscall dispatch, forwarding validation, layer routing, and memory-syscall routing.

use crate::abi::{RWF_READ_HINTS, RWF_WRITE_HINTS, truncate_int_args};
use crate::layer::Flow;
use crate::{
    Memory, Sentry, Slot, Step, errno, exec, flags, heap, lock, nr, proc, read_only, signal,
};

impl<'a, M: Memory> Sentry<'a, M> {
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
    pub(crate) fn syscall_on_slot(&mut self, nr: u64, args: [u64; 6]) -> Step {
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
    pub(crate) fn is_empty_path(&self, addr: u64) -> bool {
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
}
