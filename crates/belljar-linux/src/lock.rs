//! Locks between the processes of a world (ADR 0066): `flock`, `fcntl`'s record locks and its
//! open-file-description locks, kept in one table outside the sentry, with Linux's rules. A lock
//! that must wait is a [`Step::Block`] on the lock word; any lock that goes or shrinks moves the
//! word on, and its waiters ask again.

use crate::proc::MAX_PROCS;
use crate::thread::MAX_THREADS;
use crate::{Memory, PIPES, Sentry, Slot, Step, Wait, Wake, errno};

/// The most locks a world holds at once (ADR 0066, decision 1).
pub const LOCKS: usize = 128;
/// The wait word a lock waits on: after the processes' words, before the poll word (ADR 0066).
pub(crate) const LOCK_WORD: usize = PIPES + MAX_PROCS;

/// The last byte a lock can cover: Linux's `OFFSET_MAX`, which a length of 0 locks to.
const OFFSET_MAX: u64 = i64::MAX as u64;
/// `flock` operations.
const LOCK_SH: u64 = 1;
const LOCK_EX: u64 = 2;
const LOCK_NB: u64 = 4;
const LOCK_UN: u64 = 8;
/// `struct flock`'s `l_type`.
const F_RDLCK: i16 = 0;
const F_WRLCK: i16 = 1;
const F_UNLCK: i16 = 2;
/// `fcntl`'s lock commands.
pub(crate) const F_GETLK: u64 = 5;
pub(crate) const F_SETLK: u64 = 6;
pub(crate) const F_SETLKW: u64 = 7;
pub(crate) const F_OFD_GETLK: u64 = 36;
pub(crate) const F_OFD_SETLK: u64 = 37;
pub(crate) const F_OFD_SETLKW: u64 = 38;
/// Whether `fcntl`'s `cmd` is one of its lock commands.
pub(crate) fn is_lock_command(cmd: u64) -> bool {
    matches!(
        cmd,
        F_GETLK | F_SETLK | F_SETLKW | F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW
    )
}
/// `struct flock` on aarch64: `l_type`, `l_whence`, padding, `l_start`, `l_len`, `l_pid`, padding.
const FLOCK_SIZE: usize = 32;
/// Resource deadlock would occur.
const EDEADLK: i64 = 35;
/// No record locks available: the table is full.
const ENOLCK: i64 = 37;
/// A range past the largest offset.
const EOVERFLOW: i64 = 75;

/// Who owns a lock, and so which locks it may conflict with.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Owner {
    /// A `flock` lock, owned by a description. The tag 0, so a table of zeroes is valid.
    Flock,
    /// A record lock, owned by a process.
    Record,
    /// An open-file-description lock, owned by a description.
    Description,
}

/// One lock: bytes `start` to `end` of `file`, both included.
#[derive(Clone, Copy)]
pub(crate) struct Lock {
    file: u64,
    start: u64,
    end: u64,
    /// The description, or the process for a record lock.
    owner: u16,
    kind: Owner,
    write: bool,
}

impl Lock {
    const FREE: Lock = Lock {
        file: 0,
        start: 0,
        end: 0,
        owner: 0,
        kind: Owner::Flock,
        write: false,
    };

    fn owned_by(&self, kind: Owner, owner: u16) -> bool {
        self.kind == kind && self.owner == owner
    }

    fn overlaps(&self, start: u64, end: u64) -> bool {
        self.start <= end && start <= self.end
    }

    /// Whether this lock keeps `kind`'s `owner` from a lock over `start..=end`.
    fn conflicts(
        &self,
        file: u64,
        kind: Owner,
        owner: u16,
        start: u64,
        end: u64,
        write: bool,
    ) -> bool {
        // `flock` locks and the other two never meet; a record lock and a description's do.
        let same_space = (self.kind == Owner::Flock) == (kind == Owner::Flock);
        self.file == file
            && same_space
            && !self.owned_by(kind, owner)
            && (self.write || write)
            && self.overlaps(start, end)
    }
}

/// The world's locks, kept in the table of processes (ADR 0066, decision 1): zeroes are valid, and
/// only `Locks::used` of them count.
pub(crate) struct Table {
    locks: [Lock; LOCKS],
    /// For each thread slot waiting for a record lock, the process it waits for, plus one; 0 for
    /// none (decision 6).
    waits_for: [u8; MAX_THREADS],
}

impl Table {
    pub(crate) const NEW: Table = Table {
        locks: [Lock::FREE; LOCKS],
        waits_for: [0; MAX_THREADS],
    };
}

/// The sentry's state of the locks: the table, how many of its entries count, and the lock word.
pub(crate) struct Locks<'a> {
    table: &'a mut Table,
    pub(crate) used: usize,
    seq: u32,
    word: u64,
    waiting: bool,
    wake: bool,
}

impl<'a> Locks<'a> {
    /// No lock, and no waiter.
    pub(crate) fn new(table: &'a mut Table) -> Locks<'a> {
        table.waits_for = [0; MAX_THREADS];
        Locks {
            table,
            used: 0,
            seq: 0,
            word: 0,
            waiting: false,
            wake: false,
        }
    }

    /// Whether a lock's waiters must be woken.
    #[inline]
    pub(crate) fn waking(&self) -> bool {
        self.wake
    }

    fn all(&self) -> &[Lock] {
        &self.table.locks[..self.used]
    }

    fn remove_at(&mut self, i: usize) {
        self.used -= 1;
        self.table.locks[i] = self.table.locks[self.used];
    }

    fn push(&mut self, lock: Lock) {
        self.table.locks[self.used] = lock;
        self.used += 1;
    }

    /// Removes every lock `keep` refuses; gives whether any went.
    fn retain(&mut self, keep: impl Fn(&Lock) -> bool) -> bool {
        let mut gone = false;
        let mut i = 0;
        while i < self.used {
            if keep(&self.table.locks[i]) {
                i += 1;
            } else {
                self.remove_at(i);
                gone = true;
            }
        }
        gone
    }

    /// The first lock that keeps `kind`'s `owner` from `start..=end` of `file`.
    fn conflict(
        &self,
        file: u64,
        kind: Owner,
        owner: u16,
        start: u64,
        end: u64,
        write: bool,
    ) -> Option<Lock> {
        self.all()
            .iter()
            .find(|l| l.conflicts(file, kind, owner, start, end, write))
            .copied()
    }

    /// Sets `kind`'s `owner`'s lock over `start..=end` of `file` to `write`, or takes the range out
    /// of its locks for `None`; gives whether a lock of it went or shrank, or `ENOLCK`.
    fn set(
        &mut self,
        file: u64,
        kind: Owner,
        owner: u16,
        range: (u64, u64),
        write: Option<bool>,
    ) -> Result<bool, i64> {
        let (mut start, mut end) = range;
        let mine = |l: &Lock| l.file == file && l.owned_by(kind, owner);
        // The entries it needs: one for the lock and one more where it splits a lock in two, less
        // the locks of the owner it joins or covers whole, which go before it is added.
        let touches = |l: &Lock, start: u64, end: u64| {
            (l.end != OFFSET_MAX && l.end + 1 == start) || (end != OFFSET_MAX && end + 1 == l.start)
        };
        let split = self
            .all()
            .iter()
            .any(|l| mine(l) && Some(l.write) != write && l.start < start && l.end > end);
        let needed = usize::from(write.is_some()) + usize::from(split);
        let freed = self
            .all()
            .iter()
            .filter(|l| {
                let overlaps = l.overlaps(start, end);
                mine(l)
                    && ((Some(l.write) == write && (overlaps || touches(l, start, end)))
                        || (overlaps && l.start >= start && l.end <= end))
            })
            .count();
        if self.used + needed > LOCKS + freed {
            return Err(ENOLCK);
        }
        let mut shrank = false;
        let mut i = 0;
        while i < self.used {
            let l = self.table.locks[i];
            let touches = touches(&l, start, end);
            let overlaps = l.overlaps(start, end);
            if !mine(&l) || !(overlaps || touches) {
                i += 1;
                continue;
            }
            if Some(l.write) == write {
                // The same kind: joined into the new lock.
                start = start.min(l.start);
                end = end.max(l.end);
                self.remove_at(i);
                continue;
            }
            if !overlaps {
                i += 1;
                continue;
            }
            // The other kind, or an unlock: the range is cut out of it.
            shrank = true;
            let left = (l.start < start).then(|| Lock {
                end: start - 1,
                ..l
            });
            let right = (l.end > end).then(|| Lock {
                start: end + 1,
                ..l
            });
            match (left, right) {
                (None, None) => {
                    self.remove_at(i);
                    continue;
                }
                (Some(piece), None) | (None, Some(piece)) => self.table.locks[i] = piece,
                (Some(left), Some(right)) => {
                    self.table.locks[i] = left;
                    self.push(right);
                }
            }
            i += 1;
        }
        if let Some(write) = write {
            self.push(Lock {
                file,
                start,
                end,
                owner,
                kind,
                write,
            });
        }
        Ok(shrank)
    }
}

/// The name a lock gives the file description `d` holds open (ADR 0066, decision 2): an entry's
/// number for a file or folder, a tagged index above 32 bits for anything else.
fn file_of(d: usize, slot: &Slot) -> u64 {
    match *slot {
        Slot::File { number, .. } | Slot::Folder { number, .. } | Slot::Node { number, .. } => {
            u64::from(number)
        }
        Slot::Pipe { pipe, .. } => 1 << 32 | u64::from(pipe),
        Slot::Stream(n) => 2 << 32 | u64::from(n),
        Slot::Socket { .. }
        | Slot::Device(_)
        | Slot::Proc { .. }
        | Slot::Event(_)
        | Slot::Epoll(_)
        | Slot::Inotify(_) => 3 << 32 | d as u64,
    }
}

/// A lock's range as Linux's `flock_to_posix_lock` works it out: `base` is where `l_whence`
/// counts from.
fn range(base: u64, l_start: i64, l_len: i64) -> Result<(u64, u64), i64> {
    let start = (base as i64).checked_add(l_start).ok_or(EOVERFLOW)?;
    if start < 0 {
        return Err(errno::EINVAL);
    }
    match l_len {
        0 => Ok((start as u64, OFFSET_MAX)),
        len if len > 0 => {
            let end = start.checked_add(len - 1).ok_or(EOVERFLOW)?;
            Ok((start as u64, end as u64))
        }
        len => {
            let first = start + len;
            if first < 0 {
                return Err(errno::EINVAL);
            }
            Ok((first as u64, start as u64 - 1))
        }
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// `flock(fd, op)` (ADR 0066, decision 3).
    pub(crate) fn flock(&mut self, fd: u64, op: u64) -> Step {
        let Some(d) = self.desc_index(fd) else {
            return Step::Return(-errno::EBADF);
        };
        let Some(desc) = self.desc_at(d) else {
            return Step::Return(-errno::EBADF);
        };
        let write = match op & !LOCK_NB {
            LOCK_SH => false,
            LOCK_EX => true,
            LOCK_UN => {
                self.unlock_flock(d, file_of(d, &desc.slot));
                return Step::Return(0);
            }
            _ => return Step::Return(-errno::EINVAL),
        };
        let file = file_of(d, &desc.slot);
        let owner = d as u16;
        // A lock of this description already: kept when it is the same, or let go first, as
        // Linux converts one.
        if let Some(held) = self
            .locks
            .all()
            .iter()
            .find(|l| l.file == file && l.owned_by(Owner::Flock, owner))
            .copied()
        {
            if held.write == write {
                return Step::Return(0);
            }
            self.unlock_flock(d, file);
        }
        if self
            .locks
            .conflict(file, Owner::Flock, owner, 0, OFFSET_MAX, write)
            .is_some()
        {
            if op & LOCK_NB != 0 {
                return Step::Return(-errno::EAGAIN);
            }
            return self.wait_for_lock(None);
        }
        match self
            .locks
            .set(file, Owner::Flock, owner, (0, OFFSET_MAX), Some(write))
        {
            Ok(_) => Step::Return(0),
            Err(e) => Step::Return(-e),
        }
    }

    /// Lets go of description `d`'s `flock` lock on `file`, if it holds one.
    fn unlock_flock(&mut self, d: usize, file: u64) {
        let owner = d as u16;
        if self
            .locks
            .retain(|l| !(l.file == file && l.owned_by(Owner::Flock, owner)))
        {
            self.locks_changed();
        }
    }

    /// `fcntl`'s lock commands, `F_GETLK` to `F_OFD_SETLKW` (ADR 0066, decision 3).
    pub(crate) fn record_lock(&mut self, fd: u64, cmd: u64, arg: u64) -> Step {
        let Some(d) = self.desc_index(fd) else {
            return Step::Return(-errno::EBADF);
        };
        let Some(desc) = self.desc_at(d) else {
            return Step::Return(-errno::EBADF);
        };
        let Some(b) = self.mem.bytes(arg, FLOCK_SIZE) else {
            return Step::Return(-errno::EFAULT);
        };
        let word16 = |at: usize| i16::from_le_bytes([b[at], b[at + 1]]);
        let word64 = |at: usize| i64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]));
        let (l_type, whence, l_start, l_len) = (word16(0), word16(2), word64(8), word64(16));
        let l_pid = i32::from_le_bytes(b[24..28].try_into().unwrap_or([0; 4]));
        let description = matches!(cmd, F_OFD_GETLK | F_OFD_SETLK | F_OFD_SETLKW);
        let get = matches!(cmd, F_GETLK | F_OFD_GETLK);
        let write = match l_type {
            F_RDLCK => Some(false),
            F_WRLCK => Some(true),
            F_UNLCK if !get => None,
            _ => return Step::Return(-errno::EINVAL),
        };
        if description && l_pid != 0 {
            return Step::Return(-errno::EINVAL);
        }
        let base = match whence {
            0 => 0,
            1 => match desc.slot {
                Slot::File { offset, .. } | Slot::Node { offset, .. } => offset,
                _ => 0,
            },
            2 => match self.lock_file_size(fd, &desc.slot) {
                Ok(size) => size,
                Err(e) => return Step::Return(-e),
            },
            _ => return Step::Return(-errno::EINVAL),
        };
        let (start, end) = match range(base, l_start, l_len) {
            Ok(r) => r,
            Err(e) => return Step::Return(-e),
        };
        let file = file_of(d, &desc.slot);
        let (kind, owner) = if description {
            (Owner::Description, d as u16)
        } else {
            (Owner::Record, self.procs.cur as u16)
        };
        if get {
            let found = self
                .locks
                .conflict(file, kind, owner, start, end, write == Some(true));
            return Step::Return(self.write_conflict(arg, found));
        }
        // A read lock needs the description open for reading, a write lock for writing.
        let mode = crate::access_mode(&desc.slot) & crate::flags::ACCMODE;
        match write {
            Some(false) if mode == 1 => return Step::Return(-errno::EBADF),
            Some(true) if mode == 0 => return Step::Return(-errno::EBADF),
            _ => {}
        }
        if let Some(w) = write
            && let Some(held) = self.locks.conflict(file, kind, owner, start, end, w)
        {
            if !matches!(cmd, F_SETLKW | F_OFD_SETLKW) {
                return Step::Return(-errno::EAGAIN);
            }
            let holder = (held.kind == Owner::Record).then_some(usize::from(held.owner));
            if kind == Owner::Record
                && let Some(holder) = holder
                && self.closes_a_cycle(holder)
            {
                return Step::Return(-EDEADLK);
            }
            return self.wait_for_lock(holder.filter(|_| kind == Owner::Record));
        }
        match self.locks.set(file, kind, owner, (start, end), write) {
            Ok(shrank) => {
                if shrank {
                    self.locks_changed();
                }
                Step::Return(0)
            }
            Err(e) => Step::Return(-e),
        }
    }

    /// The size of the file `fd` names, for a range counted from its end.
    fn lock_file_size(&self, fd: u64, slot: &Slot) -> Result<u64, i64> {
        match *slot {
            Slot::File { number, .. } => Ok(self.image_bytes(number)?.len() as u64),
            Slot::Node { folder: false, .. } => self.node_size(fd),
            _ => Ok(0),
        }
    }

    /// Writes the lock that conflicts into the program's `struct flock` at `arg`, or `F_UNLCK`
    /// when none does.
    fn write_conflict(&mut self, arg: u64, found: Option<Lock>) -> i64 {
        let pid = found.map(|l| match l.kind {
            Owner::Record => self.procs.procs[usize::from(l.owner)].pid as i32,
            _ => -1,
        });
        let Some(out) = self.mem.bytes_mut(arg, FLOCK_SIZE) else {
            return -errno::EFAULT;
        };
        let (Some(l), Some(pid)) = (found, pid) else {
            out[0..2].copy_from_slice(&F_UNLCK.to_le_bytes());
            return 0;
        };
        let l_type = if l.write { F_WRLCK } else { F_RDLCK };
        let len = if l.end == OFFSET_MAX {
            0
        } else {
            l.end - l.start + 1
        };
        out[0..2].copy_from_slice(&l_type.to_le_bytes());
        out[2..4].copy_from_slice(&0i16.to_le_bytes());
        out[8..16].copy_from_slice(&l.start.to_le_bytes());
        out[16..24].copy_from_slice(&len.to_le_bytes());
        out[24..28].copy_from_slice(&pid.to_le_bytes());
        0
    }

    /// Whether the calling process waiting for a record lock of process `holder` closes a cycle:
    /// what `holder` waits for, and what that waits for, leads back to the caller (decision 6).
    fn closes_a_cycle(&self, holder: usize) -> bool {
        let me = self.procs.cur;
        let mut q = holder;
        for _ in 0..MAX_PROCS {
            if q == me {
                return true;
            }
            let next = (0..MAX_THREADS).find_map(|s| {
                let to = self.locks.table.waits_for[s];
                (self.waiting & (1 << s) != 0
                    && to != 0
                    && self.threads.process_of(s) == Some(q as u8))
                .then(|| usize::from(to - 1))
            });
            match next {
                Some(n) => q = n,
                None => return false,
            }
        }
        false
    }

    /// The thread waits for a change of the locks; while it waits for a record lock of process
    /// `holder`, its slot names it (decision 6).
    fn wait_for_lock(&mut self, holder: Option<usize>) -> Step {
        if self.locks.word == 0 {
            self.locks.word = self.mem.set_wait_word(LOCK_WORD, self.locks.seq);
        }
        self.locks.waiting = true;
        let wait = Wait {
            addr: self.locks.word,
            value: self.locks.seq,
            bitset: u32::MAX,
            timeout_ns: None,
        };
        let step = self.waits(Step::Block(wait));
        if let (Step::Block(_), Some(holder)) = (step, holder) {
            self.locks.table.waits_for[self.threads.slot()] = holder as u8 + 1;
        }
        step
    }

    /// A thread's call waits: whatever it waited for before, it does not wait for a record lock
    /// now, unless [`Self::wait_for_lock`] says so after.
    pub(crate) fn not_waiting_for_lock(&mut self, slot: usize) {
        self.locks.table.waits_for[slot] = 0;
    }

    /// A lock went or shrank: the lock word moves on, its waiters are woken after the call, and
    /// none of them waits for a record lock until it asks again.
    fn locks_changed(&mut self) {
        self.locks.seq = self.locks.seq.wrapping_add(1);
        self.locks.word = self.mem.set_wait_word(LOCK_WORD, self.locks.seq);
        if core::mem::take(&mut self.locks.waiting) {
            self.locks.wake = true;
            self.locks.table.waits_for = [0; MAX_THREADS];
        }
    }

    /// The wake of the locks' waiters, once, after the call that let a lock go.
    pub(crate) fn lock_wake_due(&mut self) -> Option<Wake> {
        core::mem::take(&mut self.locks.wake).then_some(Wake {
            addr: self.locks.word,
            count: i32::MAX as u32,
            bitset: u32::MAX,
        })
    }

    /// Description `d` closed with its last descriptor: its `flock` and open-file-description
    /// locks go (decision 7).
    pub(crate) fn desc_locks_closed(&mut self, d: usize) {
        let owner = d as u16;
        if self
            .locks
            .retain(|l| !(l.owned_by(Owner::Flock, owner) || l.owned_by(Owner::Description, owner)))
        {
            self.locks_changed();
        }
    }

    /// Process `p` closed a descriptor of description `d`: its record locks on that file go
    /// (decision 7).
    pub(crate) fn record_locks_closed(&mut self, d: usize, p: usize) {
        let Some(desc) = self.desc_at(d) else {
            return;
        };
        let file = file_of(d, &desc.slot);
        let owner = p as u16;
        if self
            .locks
            .retain(|l| !(l.file == file && l.owned_by(Owner::Record, owner)))
        {
            self.locks_changed();
        }
    }

    /// Process `p` ended: every record lock of it goes.
    pub(crate) fn process_locks_closed(&mut self, p: usize) {
        let owner = p as u16;
        if self.locks.retain(|l| !l.owned_by(Owner::Record, owner)) {
            self.locks_changed();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_range_is_worked_out_as_linux_does() {
        assert_eq!(range(0, 0, 0), Ok((0, OFFSET_MAX)));
        assert_eq!(range(10, 5, 3), Ok((15, 17)));
        assert_eq!(range(10, 0, -4), Ok((6, 9)));
        assert_eq!(range(0, -1, 1), Err(errno::EINVAL));
        assert_eq!(range(2, 0, -3), Err(errno::EINVAL));
        assert_eq!(range(0, i64::MAX, 2), Err(EOVERFLOW));
        assert_eq!(range(1, i64::MAX, 1), Err(EOVERFLOW));
    }
}
