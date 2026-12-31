//! Pipes: 64 KiB each, in memory the program cannot reach, read and written as
//! `pipe(7)` says. A call that must wait answers [`Step::Block`]: the caller waits on the host on
//! the pipe's change counter, then asks the same call again.

use crate::fd::{O_CLOEXEC, O_NONBLOCK};
use crate::{MAX_THREADS, Memory, Sentry, Slot, Step, Wait, Wake, errno, nr};

/// The pipes a world may have at once: 1,024 descriptions, three of them the streams, hold no
/// more than 510 whole pipes, and one more keeps the bits of the pipes and the poll word at 512.
pub const PIPES: usize = 511;
/// The words of the bit set of the pipes and the poll word to wake.
const WAKE_WORDS: usize = (PIPES + 1).div_ceil(64);
/// The pipes whose buffers share one 2 MiB block, which the memory backs at the first of them.
pub const PIPES_PER_BLOCK: usize = (2 << 20) / PIPE_SIZE;
/// The bytes a pipe holds, Linux's default.
pub const PIPE_SIZE: usize = 64 << 10;
/// The most bytes a write puts into a pipe whole, at once (`PIPE_BUF`).
pub const PIPE_BUF: usize = 4096;

/// `fcntl` commands of a pipe's size.
pub(crate) const F_SETPIPE_SZ: u64 = 1031;
pub(crate) const F_GETPIPE_SZ: u64 = 1032;
/// Permission denied: a pipe larger than it is.
pub(crate) const EPERM: i64 = 1;
/// No such device or address: a FIFO opened to write without waiting has no reader.
const ENXIO: i64 = 6;
/// Too many open files in the system: every pipe is in use.
const ENFILE: i64 = 23;
/// Broken pipe: no reader is open.
const EPIPE: i64 = 32;
/// The most pieces a `writev` takes, Linux's `UIO_MAXIOV`.
pub(crate) const UIO_MAXIOV: u64 = 1024;

/// What a write takes its bytes from: one buffer, or the `iovec` table of a `writev`.
#[derive(Clone, Copy)]
pub(crate) enum Pieces {
    One(u64, u64),
    Vector(u64, u64),
}

impl Pieces {
    fn count(self) -> u64 {
        match self {
            Pieces::One(..) => 1,
            Pieces::Vector(_, n) => n,
        }
    }
}

/// An open of a FIFO that waits for its other end: the pipe, the end it opens, and the other
/// end's count of opens when it began to wait.
#[derive(Clone, Copy)]
struct FifoWait {
    pipe: u16,
    write: bool,
    seen: u16,
}

/// One pipe's state. Its bytes are the memory's ([`Memory::pipe_copy`]). A pipe of zeroes is
/// free.
#[derive(Clone, Copy, Default)]
pub(crate) struct Pipe {
    used: bool,
    /// Where the next byte to read is in the buffer.
    head: u32,
    /// The bytes waiting.
    len: u32,
    readers: u8,
    writers: u8,
    /// The change counter, also in the word at `word`, which the host reads for a wait.
    seq: u32,
    word: u64,
    /// Whether a thread waits on the counter, so a change must wake it.
    waiting: bool,
    /// The FIFO this pipe is joined to, by its entry's number; `None` for a pipe of `pipe2`.
    node: Option<poet_vm_image::Number>,
    /// The opens of a FIFO's read end and of its write end so far, each wrapping, so an open
    /// that waits sees the other end come even if it went again before the wait ended.
    opens: [u16; 2],
}

impl Pipe {
    /// The bytes waiting, for `FIONREAD` and `poll`.
    pub(crate) fn waiting(&self) -> u32 {
        self.len
    }
}

/// The pipes' state, and each thread's progress through a blocking write that waits partway. The
/// pipes themselves are in the table apart from the sentry, where a pipe of zeroes is free; what
/// every call may look at, the bits to wake and the poll word, is the sentry's own.
pub(crate) struct Pipes<'a> {
    pub(crate) pipes: &'a mut [Pipe; PIPES],
    written: [u32; MAX_THREADS],
    /// Each thread's open of a FIFO that waits for the other end, counted in the pipe already.
    fifo_waits: [Option<FifoWait>; MAX_THREADS],
    /// The pipes whose waiters must be woken, a bit each; bit [`PIPES`] is the word a `poll`
    /// waits on.
    wakes: Wakes,
    /// What a `poll` that waits waits on.
    poll: PollWord,
}

/// The word every waiting `poll` waits on: any change of a pipe or an event counter moves it, as a change of one of
/// the descriptors polled may be what the poll waits for.
#[derive(Clone, Copy, Default)]
struct PollWord {
    seq: u32,
    word: u64,
    /// Whether a `poll` waits, so a change must wake it.
    waiting: bool,
}

/// A bit for each pipe and one for the poll word.
#[derive(Clone, Copy)]
struct Wakes([u64; WAKE_WORDS]);

impl Wakes {
    fn set(&mut self, bit: usize) {
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|&w| w == 0)
    }

    /// Takes the lowest bit set, if any.
    fn take(&mut self) -> Option<usize> {
        let (i, w) = self.0.iter_mut().enumerate().find(|(_, w)| **w != 0)?;
        let bit = w.trailing_zeros() as usize;
        *w &= *w - 1;
        Some(i * 64 + bit)
    }
}

impl Pipe {
    /// A free pipe, all zeroes.
    pub(crate) const FREE: Pipe = Pipe {
        used: false,
        head: 0,
        len: 0,
        readers: 0,
        writers: 0,
        seq: 0,
        word: 0,
        waiting: false,
        node: None,
        opens: [0; 2],
    };
}

impl<'a> Pipes<'a> {
    /// The pipes of `table`, every one made free, and nothing to wake.
    pub(crate) fn new(table: &'a mut [Pipe; PIPES]) -> Pipes<'a> {
        table.fill(Pipe::FREE);
        Pipes {
            pipes: table,
            written: [0; MAX_THREADS],
            fifo_waits: [None; MAX_THREADS],
            wakes: Wakes([0; WAKE_WORDS]),
            poll: PollWord::default(),
        }
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// `pipe2`: a pipe, its read end and its write end, whose descriptors are written at `out`.
    pub(crate) fn pipe2(&mut self, out: u64, pipe_flags: u64) -> i64 {
        if pipe_flags & !(O_CLOEXEC | O_NONBLOCK) != 0 {
            return -errno::EINVAL;
        }
        if self.mem.bytes_mut(out, 8).is_none() {
            return -errno::EFAULT;
        }
        let Some(p) = self.pipes.pipes.iter().position(|p| !p.used) else {
            return -ENFILE;
        };
        // Two descriptors and two descriptions, all free before any is taken.
        let free_fds = self.free_fds();
        let free_descs = self.free_descs();
        if free_fds < 2 || free_descs < 2 {
            return -errno::EMFILE;
        }
        if !self.mem.back_pipe(p) {
            return -errno::ENOMEM;
        }
        let mut ends = [0i32; 2];
        for (i, write) in [false, true].into_iter().enumerate() {
            let Ok(fd) = self.install(Slot::Pipe {
                pipe: p as u16,
                read: !write,
                write,
            }) else {
                return -errno::EMFILE;
            };
            if pipe_flags & O_NONBLOCK != 0
                && let Some(d) = self.desc_index(fd as u64)
                && let Some(desc) = self.desc_at_mut(d)
            {
                desc.nonblock = true;
            }
            self.mark_cloexec(fd as i64, pipe_flags & O_CLOEXEC != 0);
            ends[i] = fd as i32;
        }
        self.start_pipe(p);
        if let Some(bytes) = self.mem.bytes_mut(out, 8) {
            bytes[..4].copy_from_slice(&ends[0].to_le_bytes());
            bytes[4..].copy_from_slice(&ends[1].to_le_bytes());
        }
        0
    }

    /// Pipe `p`, free, is in use with one reader and one writer and nothing in it.
    pub(crate) fn start_pipe(&mut self, p: usize) {
        let pipe = &mut self.pipes.pipes[p];
        let seq = pipe.seq.wrapping_add(1);
        *pipe = Pipe {
            used: true,
            readers: 1,
            writers: 1,
            seq,
            ..Pipe::default()
        };
        pipe.word = self.mem.set_wait_word(p, seq);
    }

    /// `openat` of the FIFO whose entry is `number`, with `oflags`, as `fifo(7)` says (ADR rncn,
    /// decision 28): the opener
    /// joins the FIFO's pipe, made when no end is open. An open to read waits for a writer, and
    /// one to write for a reader, unless `O_NONBLOCK`, with which an open to read goes on and one
    /// to write with no reader is `ENXIO`; `O_RDWR` is both ends and never waits. A wait is asked
    /// again as the call, counted in the pipe meanwhile so the other end's open sees it, and taken
    /// out again when a signal cuts it short.
    pub(crate) fn open_fifo(&mut self, number: poet_vm_image::Number, oflags: u64) -> Step {
        let me = self.threads.slot();
        let (read, write) = match oflags & 3 {
            0 => (true, false),
            1 => (false, true),
            2 => (true, true),
            _ => return Step::Return(-errno::EINVAL),
        };
        if let Some(wait) = self.pipes.fifo_waits[me] {
            let p = usize::from(wait.pipe);
            let same = self.pipes.pipes[p].used && self.pipes.pipes[p].node == Some(number);
            if same && wait.write == write && read != write {
                return self.fifo_wait_again(p, wait, oflags);
            }
            // A wait left from another call: its count goes before this open.
            self.fifo_wait_ends(me);
        }
        if self.free_fds() < 1 || self.free_descs() < 1 {
            return Step::Return(-errno::EMFILE);
        }
        let found = (0..PIPES).find(|&p| {
            let pipe = &self.pipes.pipes[p];
            pipe.used && pipe.node == Some(number)
        });
        let p = match found {
            Some(p) => p,
            None => {
                if !read && oflags & O_NONBLOCK != 0 {
                    return Step::Return(-ENXIO);
                }
                let Some(p) = self.pipes.pipes.iter().position(|p| !p.used) else {
                    return Step::Return(-ENFILE);
                };
                if !self.mem.back_pipe(p) {
                    return Step::Return(-errno::ENOMEM);
                }
                self.start_pipe(p);
                let pipe = &mut self.pipes.pipes[p];
                (pipe.readers, pipe.writers, pipe.node) = (0, 0, Some(number));
                p
            }
        };
        let pipe = &mut self.pipes.pipes[p];
        if !read && pipe.readers == 0 && oflags & O_NONBLOCK != 0 {
            return Step::Return(-ENXIO);
        }
        if read {
            pipe.readers = pipe.readers.saturating_add(1);
            pipe.opens[0] = pipe.opens[0].wrapping_add(1);
        }
        if write {
            pipe.writers = pipe.writers.saturating_add(1);
            pipe.opens[1] = pipe.opens[1].wrapping_add(1);
        }
        let other_open = if read { pipe.writers } else { pipe.readers } > 0;
        let seen = pipe.opens[usize::from(read)];
        self.changed(p);
        if read && write || other_open || oflags & O_NONBLOCK != 0 {
            return self.fifo_install(p, (read, write), oflags);
        }
        let wait = FifoWait {
            pipe: p as u16,
            write,
            seen,
        };
        self.pipes.fifo_waits[me] = Some(wait);
        self.fifo_block(p)
    }

    /// An open of FIFO pipe `p` that waited is asked again: it goes on once the other end is open,
    /// or was opened since it began to wait, and waits again otherwise.
    fn fifo_wait_again(&mut self, p: usize, wait: FifoWait, oflags: u64) -> Step {
        let pipe = &self.pipes.pipes[p];
        let (others, opens) = if wait.write {
            (pipe.readers, pipe.opens[0])
        } else {
            (pipe.writers, pipe.opens[1])
        };
        if others > 0 || opens != wait.seen {
            self.pipes.fifo_waits[self.threads.slot()] = None;
            return self.fifo_install(p, (!wait.write, wait.write), oflags);
        }
        self.fifo_block(p)
    }

    /// Waits on FIFO pipe `p` for its other end; a wait a signal cuts short takes the open's
    /// count out of the pipe.
    fn fifo_block(&mut self, p: usize) -> Step {
        let step = self.block_on(p);
        if let Step::Return(_) = step {
            self.fifo_wait_ends(self.threads.slot());
        }
        step
    }

    /// The open of FIFO pipe `p`, counted already, gets its descriptor: `O_NONBLOCK` is its status.
    fn fifo_install(&mut self, p: usize, (read, write): (bool, bool), oflags: u64) -> Step {
        let slot = Slot::Pipe {
            pipe: p as u16,
            read,
            write,
        };
        match self.install(slot) {
            Ok(fd) => {
                if oflags & O_NONBLOCK != 0
                    && let Some(desc) = self.desc_index(fd as u64).and_then(|d| self.desc_at_mut(d))
                {
                    desc.nonblock = true;
                }
                Step::Return(fd as i64)
            }
            Err(e) => {
                if read {
                    self.pipe_end_closed(p, false);
                }
                if write {
                    self.pipe_end_closed(p, true);
                }
                Step::Return(-e)
            }
        }
    }

    /// The open of a FIFO that the thread in `slot` waited in ends with no descriptor: its count
    /// leaves the pipe.
    fn fifo_wait_ends(&mut self, slot: usize) {
        if let Some(wait) = self.pipes.fifo_waits[slot].take() {
            self.pipe_end_closed(usize::from(wait.pipe), wait.write);
        }
    }

    /// The threads in `slots`, a bit each, stop with their process: an open of a FIFO that one
    /// waited in leaves its pipe.
    pub(crate) fn fifo_threads_stopped(&mut self, slots: u64) {
        for slot in 0..MAX_THREADS.min(64) {
            if slots & 1 << slot != 0 {
                self.fifo_wait_ends(slot);
            }
        }
    }

    /// Two pipes that are free, or `None`.
    pub(crate) fn two_free_pipes(&self) -> Option<(usize, usize)> {
        let mut free = (0..PIPES).filter(|&p| !self.pipes.pipes[p].used);
        Some((free.next()?, free.next()?))
    }

    /// A call on an end of pipe `p`.
    pub(crate) fn on_pipe(
        &mut self,
        p: usize,
        (read, write): (bool, bool),
        nonblock: bool,
        nr: u64,
        a: [u64; 6],
    ) -> Option<Step> {
        Some(match nr {
            nr::READ if read => self.pipe_read(p, nonblock, a[1], a[2]),
            nr::WRITE if write => self.pipe_write(p, nonblock, Pieces::One(a[1], a[2]), true),
            nr::WRITEV if write && a[2] > UIO_MAXIOV => Step::Return(-errno::EINVAL),
            nr::WRITEV if write => self.pipe_write(p, nonblock, Pieces::Vector(a[1], a[2]), true),
            nr::READ | nr::WRITE | nr::WRITEV => Step::Return(-errno::EBADF),
            _ => {
                return self.on_fifo(nr, a, self.pipes.pipes[p].waiting(), crate::fd::FIFO_MODE);
            }
        })
    }

    /// Piece `i` of a write: its address and length, read from the `iovec` table of a `writev`.
    fn piece(&self, pieces: Pieces, i: u64) -> Result<(u64, u64), i64> {
        match pieces {
            Pieces::One(addr, len) => Ok((addr, len)),
            Pieces::Vector(iov, _) => {
                let entry = self.mem.bytes(iov + i * 16, 16).ok_or(errno::EFAULT)?;
                let word =
                    |n: usize| u64::from_le_bytes(entry[n..n + 8].try_into().unwrap_or_default());
                Ok((word(0), word(8)))
            }
        }
    }

    /// Reads up to `count` bytes of pipe `p` into `buf`.
    pub(crate) fn pipe_read(&mut self, p: usize, nonblock: bool, buf: u64, count: u64) -> Step {
        self.pipe_read_pieces(p, nonblock, Pieces::One(buf, count), false)
    }

    /// Reads available bytes of pipe `p` into `pieces`; when `peek` is set, leaves the bytes in
    /// the pipe.
    pub(crate) fn pipe_read_pieces(
        &mut self,
        p: usize,
        nonblock: bool,
        pieces: Pieces,
        peek: bool,
    ) -> Step {
        let mut total = 0u64;
        for i in 0..pieces.count() {
            match self.piece(pieces, i) {
                Ok((_, len)) => total = total.saturating_add(len),
                Err(e) => return Step::Return(-e),
            }
        }
        if total == 0 {
            return Step::Return(0);
        }
        let pipe = self.pipes.pipes[p];
        if pipe.len == 0 {
            return match (pipe.writers, nonblock) {
                (0, _) => Step::Return(0),
                (_, true) => Step::Return(-errno::EAGAIN),
                _ => self.block_on(p),
            };
        }
        let mut head = pipe.head as usize;
        let mut left = (pipe.len as usize).min(usize::try_from(total).unwrap_or(usize::MAX));
        let mut done = 0usize;
        for i in 0..pieces.count() {
            if left == 0 {
                break;
            }
            let (base, len) = match self.piece(pieces, i) {
                Ok(piece) => piece,
                Err(e) => return Step::Return(-e),
            };
            let n = left.min(usize::try_from(len).unwrap_or(usize::MAX));
            if n == 0 {
                continue;
            }
            if self.copy(p, head, base, n, false).is_none() {
                if done > 0 {
                    break;
                }
                return Step::Return(-errno::EFAULT);
            }
            head = (head + n) % PIPE_SIZE;
            left -= n;
            done += n;
        }
        if !peek && done > 0 {
            let pipe = &mut self.pipes.pipes[p];
            pipe.head = head as u32;
            pipe.len -= done as u32;
            self.changed(p);
        }
        Step::Return(done as i64)
    }

    /// Writes `pieces` to pipe `p` as `pipe(7)` says: up to `PIPE_BUF` whole, more in parts until
    /// every byte is in, waiting between them; with `O_NONBLOCK`, what fits. A write with no
    /// reader raises `SIGPIPE` when `signal` is set.
    pub(crate) fn pipe_write(
        &mut self,
        p: usize,
        nonblock: bool,
        pieces: Pieces,
        signal: bool,
    ) -> Step {
        let me = self.threads.slot();
        let finish = |s: &mut Self, value: i64| {
            s.pipes.written[me] = 0;
            Step::Return(value)
        };
        let mut total = 0u64;
        for i in 0..pieces.count() {
            match self.piece(pieces, i) {
                Ok((_, len)) => total = total.saturating_add(len),
                Err(e) => return finish(self, -e),
            }
        }
        let mut done = u64::from(self.pipes.written[me]);
        if total == 0 {
            return finish(self, 0);
        }
        if self.pipes.pipes[p].readers == 0 {
            // A write with no reader is EPIPE, after a SIGPIPE.
            let answer = finish(self, if done > 0 { done as i64 } else { -EPIPE });
            if !signal {
                return answer;
            }
            return self.raise(crate::signal::SIGPIPE).unwrap_or(answer);
        }
        let room = (PIPE_SIZE - self.pipes.pipes[p].len as usize) as u64;
        let need = if total <= PIPE_BUF as u64 { total } else { 1 };
        if room < need {
            if nonblock {
                return finish(self, -errno::EAGAIN);
            }
            self.pipes.written[me] = done as u32;
            return self.block_on(p);
        }
        let mut left = room.min(total - done);
        // Skip what an earlier part of this call wrote, then copy piece by piece.
        let mut skip = done;
        for i in 0..pieces.count() {
            if left == 0 {
                break;
            }
            let (base, len) = match self.piece(pieces, i) {
                Ok(piece) => piece,
                Err(e) => return finish(self, -e),
            };
            if skip >= len {
                skip -= len;
                continue;
            }
            let n = (len - skip).min(left);
            let pipe = self.pipes.pipes[p];
            let tail = (pipe.head as usize + pipe.len as usize) % PIPE_SIZE;
            if self.copy(p, tail, base + skip, n as usize, true).is_none() {
                if done > 0 {
                    self.changed(p);
                    return finish(self, done as i64);
                }
                return finish(self, -errno::EFAULT);
            }
            self.pipes.pipes[p].len += n as u32;
            done += n;
            left -= n;
            skip = 0;
        }
        self.changed(p);
        if done < total && !nonblock {
            self.pipes.written[me] = done as u32;
            return self.block_on(p);
        }
        finish(self, done as i64)
    }

    /// Copies `len` bytes between the program's `addr` and pipe `p`'s ring at `at`, in up to two
    /// pieces where the ring wraps.
    fn copy(&mut self, p: usize, at: usize, addr: u64, len: usize, into_pipe: bool) -> Option<()> {
        let first = len.min(PIPE_SIZE - at);
        self.mem.pipe_copy(p, at, addr, first, into_pipe)?;
        if first < len {
            self.mem
                .pipe_copy(p, 0, addr + first as u64, len - first, into_pipe)?;
        }
        Some(())
    }

    /// The thread waits for a change of pipe `p`.
    fn block_on(&mut self, p: usize) -> Step {
        let pipe = &mut self.pipes.pipes[p];
        pipe.waiting = true;
        let wait = Wait {
            addr: pipe.word,
            value: pipe.seq,
            bitset: u32::MAX,
            timeout_ns: None,
        };
        self.waits(Step::Block(wait))
    }

    /// Pipe `p` changed: its counter moves on, and its waiters are woken after the call.
    fn changed(&mut self, p: usize) {
        let pipe = &mut self.pipes.pipes[p];
        pipe.seq = pipe.seq.wrapping_add(1);
        let seq = pipe.seq;
        if core::mem::take(&mut pipe.waiting) {
            self.pipes.wakes.set(p);
        }
        self.mem.set_wait_word(p, seq);
        self.any_changed();
    }

    /// A pipe or an event counter changed: a `poll` that waits is woken.
    pub(crate) fn any_changed(&mut self) {
        if self.pipes.poll.waiting {
            self.poll_changed();
        }
    }

    /// Pipe `p`'s change counter, for an edge-triggered epoll entry.
    pub(crate) fn pipe_seq(&self, p: usize) -> u32 {
        self.pipes.pipes[p].seq
    }

    /// A pipe changed while a `poll` waits: the poll word moves on and its waiters are woken.
    fn poll_changed(&mut self) {
        let poll = &mut self.pipes.poll;
        poll.seq = poll.seq.wrapping_add(1);
        poll.waiting = false;
        let seq = poll.seq;
        self.pipes.wakes.set(PIPES);
        self.mem.set_wait_word(crate::WAIT_WORDS - 1, seq);
    }

    /// A `poll` finds nothing ready: the thread waits for a change of any pipe, for `timeout_ns`
    /// at most when given, then asks the same call again.
    pub(crate) fn poll_wait(&mut self, timeout_ns: Option<u64>) -> Step {
        let poll = &mut self.pipes.poll;
        if poll.word == 0 {
            poll.word = self.mem.set_wait_word(crate::WAIT_WORDS - 1, poll.seq);
        }
        let poll = &mut self.pipes.poll;
        poll.waiting = true;
        let wait = Wait {
            addr: poll.word,
            value: poll.seq,
            bitset: u32::MAX,
            timeout_ns,
        };
        self.waits(Step::Block(wait))
    }

    /// The last descriptor of an end of pipe `p` closed.
    pub(crate) fn pipe_end_closed(&mut self, p: usize, write: bool) {
        let pipe = &mut self.pipes.pipes[p];
        if write {
            pipe.writers = pipe.writers.saturating_sub(1);
        } else {
            pipe.readers = pipe.readers.saturating_sub(1);
        }
        let free = pipe.readers == 0 && pipe.writers == 0;
        self.changed(p);
        if free {
            self.pipes.pipes[p].used = false;
        }
    }

    /// Re-opens a closed end of an active pipe `p` (used when a PTY slave is re-opened while its
    /// master remains open).
    pub(crate) fn pipe_reopen_end(&mut self, p: usize, write: bool) {
        let pipe = &mut self.pipes.pipes[p];
        if write {
            pipe.writers = pipe.writers.saturating_add(1);
        } else {
            pipe.readers = pipe.readers.saturating_add(1);
        }
        self.changed(p);
    }

    /// The bytes waiting in pipe `p`.
    pub(crate) fn pipes_waiting(&self, p: usize) -> u32 {
        self.pipes.pipes[p].waiting()
    }

    /// The `poll` events of an end of pipe `p`: readable with bytes, hung up with no
    /// writer; writable with room, in error with no reader.
    pub(crate) fn pipe_events(&self, p: usize, write: bool) -> (bool, bool, bool) {
        let pipe = &self.pipes.pipes[p];
        if write {
            (false, (pipe.len as usize) < PIPE_SIZE, pipe.readers == 0)
        } else {
            (pipe.len > 0, false, pipe.writers == 0)
        }
    }

    /// The next futex wake the caller carries out after a call, for a pipe that changed while a
    /// thread waited on it; one each, until `None`.
    #[inline]
    pub fn wake_due(&mut self) -> Option<Wake> {
        if self.pipes.wakes.is_empty() && !self.procs.waking() && !self.locks.waking() {
            return None;
        }
        let Some(p) = self.pipes.wakes.take() else {
            // Then a process whose children changed, then the locks.
            return match self.process_wake_due() {
                Some(addr) => Some(Wake {
                    addr,
                    count: i32::MAX as u32,
                    bitset: u32::MAX,
                }),
                None => self.lock_wake_due(),
            };
        };
        Some(Wake {
            addr: if p == PIPES {
                self.pipes.poll.word
            } else {
                self.pipes.pipes[p].word
            },
            count: i32::MAX as u32,
            bitset: u32::MAX,
        })
    }
}
