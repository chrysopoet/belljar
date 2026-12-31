//! The threads of a world's process: `clone` of a thread, its ID and its end, and the
//! calls that wait (the futex and the sleeps). The sentry decides each one here; a call that must
//! block, or start a vCPU, is a [`Step`] the caller carries out on the host, after it has let go
//! of the sentry, so a thread that waits never holds up another.

use crate::event::{EPOLLERR, EPOLLHUP, EPOLLIN, EPOLLOUT, EPOLLRDNORM, EPOLLWRNORM};
use crate::{Memory, Sentry, Step, errno, nr, process::PID};

/// The most threads a world runs at once: the vCPUs a VM may have.
pub const MAX_THREADS: usize = 64;

/// The process of a thread whose process ended while it ran: its slot stays taken
/// until the caller has stopped it, so no new thread shares its sentry stack meanwhile.
const ENDING: u8 = u8::MAX;

const CLONE_VM: u64 = 0x100;
const CLONE_FS: u64 = 0x200;
const CLONE_FILES: u64 = 0x400;
const CLONE_SIGHAND: u64 = 0x800;
const CLONE_THREAD: u64 = 0x1_0000;
const CLONE_SYSVSEM: u64 = 0x4_0000;
const CLONE_SETTLS: u64 = 0x8_0000;
const CLONE_PARENT_SETTID: u64 = 0x10_0000;
const CLONE_CHILD_CLEARTID: u64 = 0x20_0000;
/// Ignored by Linux since 2.6; musl still passes it.
const CLONE_DETACHED: u64 = 0x40_0000;
const CLONE_CHILD_SETTID: u64 = 0x100_0000;
/// What a thread shares with the thread that made it: everything a C library's threads ask for.
pub const THREAD_FLAGS: u64 = CLONE_VM | CLONE_FS | CLONE_FILES | CLONE_SIGHAND | CLONE_THREAD;
/// What a thread's `clone` may add to [`THREAD_FLAGS`].
const THREAD_OPTIONS: u64 = CLONE_SYSVSEM
    | CLONE_SETTLS
    | CLONE_PARENT_SETTID
    | CLONE_CHILD_CLEARTID
    | CLONE_DETACHED
    | CLONE_CHILD_SETTID;

const FUTEX_WAIT: u64 = 0;
const FUTEX_WAKE: u64 = 1;
const FUTEX_WAIT_BITSET: u64 = 9;
const FUTEX_WAKE_BITSET: u64 = 10;
const FUTEX_PRIVATE_FLAG: u64 = 128;
const FUTEX_CLOCK_REALTIME: u64 = 256;
const CLOCK_REALTIME: u64 = 0;
pub(crate) const TIMER_ABSTIME: u64 = 1;
const NS: i64 = 1_000_000_000;

/// A thread the caller starts on a vCPU of its own: the thread's slot and ID, and the stack and the
/// thread pointer it begins with. Every other register is the parent's, with `x0` zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewThread {
    /// The thread's slot, below [`MAX_THREADS`]: the caller's index for the vCPU.
    pub slot: u32,
    /// The thread ID the program sees.
    pub tid: i64,
    /// The stack pointer the thread starts with.
    pub stack: u64,
    /// The thread pointer (`TPIDR_EL0`), or `None` to keep the parent's.
    pub tls: Option<u64>,
    /// The first thread of a process that `vfork` started: the parent's call is asked
    /// again once the thread runs, and answers when the child lets go. A stack of 0 is the
    /// parent's own stack pointer.
    pub vfork: bool,
    /// The memory's name for the address space the thread runs, when it is the first thread of a
    /// process that `fork` started: a copy of its parent's, which the caller's vCPU
    /// for the thread runs from the start. `None`: the parent's own space. A stack of 0 is the
    /// parent's own stack pointer, as for `vfork`.
    pub space: Option<u32>,
}

/// A futex wait the caller carries out on the host: while the 32-bit word at `addr` holds
/// `value`, the thread sleeps until a wake with a common bit in `bitset`, or the timeout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wait {
    /// The word's address in the program's memory, which the sentry has backed.
    pub addr: u64,
    /// The value the word must still hold for the thread to sleep.
    pub value: u32,
    /// The wakes this wait answers.
    pub bitset: u32,
    /// The longest the thread sleeps, in nanoseconds, or `None` for no limit.
    pub timeout_ns: Option<u64>,
}

/// A futex wake the caller carries out on the host: up to `count` threads waiting on `addr` with
/// a common bit in `bitset`. The answer is the number woken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wake {
    /// The word's address.
    pub addr: u64,
    /// The most threads to wake.
    pub count: u32,
    /// The waits this wake answers.
    pub bitset: u32,
}

/// The end of one thread that is not the last: the caller ends its vCPU, and wakes one waiter on
/// `clear_tid` when it is not zero, where the sentry has written zero (`CLONE_CHILD_CLEARTID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadExit {
    /// The status the thread gave.
    pub status: i32,
    /// The word the sentry cleared, or zero.
    pub clear_tid: u64,
}

#[derive(Clone, Copy)]
struct Thread {
    tid: i64,
    /// The process it belongs to.
    proc: u8,
    /// The child this thread started with `vfork` and waits for.
    vfork_child: Option<u8>,
    /// Where the thread's ID is cleared, and a waiter woken, when it ends.
    clear_tid: u64,
    /// The thread's signal mask, its pending signals and its alternate stack.
    pub(crate) sig: crate::signal::ThreadSignals,
    /// The monotonic time a `poll` that waits gives up at, or 0.
    pub(crate) poll_until: u64,
}

/// The world's threads by slot. Slot 0 is the first thread, whose ID is the process's.
pub(crate) struct Threads {
    slots: [Option<Thread>; MAX_THREADS],
    current: usize,
    pub(crate) next_tid: i64,
    /// The slots of threads the host is starting, a bit each: not running yet, so a stop of their
    /// process cannot reach them.
    starting: u64,
}

impl Threads {
    pub(crate) const fn new() -> Threads {
        let mut slots = [None; MAX_THREADS];
        slots[0] = Some(Thread {
            tid: PID,
            proc: 0,
            vfork_child: None,
            clear_tid: 0,
            sig: crate::signal::ThreadSignals::NEW,
            poll_until: 0,
        });
        Threads {
            slots,
            current: 0,
            next_tid: PID + 1,
            starting: 0,
        }
    }

    /// The slot of the thread whose call is being answered.
    pub(crate) fn slot(&self) -> usize {
        self.current
    }

    fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    /// The threads of process `p`.
    pub(crate) fn of_process(&self, p: u8) -> usize {
        self.slots.iter().flatten().filter(|t| t.proc == p).count()
    }

    /// The process of the thread in `slot`.
    pub(crate) fn process_of(&self, slot: usize) -> Option<u8> {
        self.slots.get(slot).copied().flatten().map(|t| t.proc)
    }

    // A child can exit before its creator gets the host's reply. That reply
    // still names the slot and must never confirm or stop a later occupant.
    fn vacant(&self) -> Option<usize> {
        self.slots
            .iter()
            .enumerate()
            .position(|(i, slot)| slot.is_none() && self.starting & (1 << i) == 0)
    }

    /// A new thread of process `p`, the first of a new process: its slot and ID.
    pub(crate) fn add(&mut self, p: u8) -> Option<(u32, i64)> {
        let mask = self.slots[self.current].map_or(0, |t| t.sig.mask);
        let slot = self.vacant()?;
        let tid = self.next_tid;
        self.next_tid += 1;
        self.slots[slot] = Some(Thread {
            tid,
            proc: p,
            vfork_child: None,
            clear_tid: 0,
            sig: crate::signal::ThreadSignals::inheriting(mask),
            poll_until: 0,
        });
        Some((slot as u32, tid))
    }

    /// Frees the slot of a thread the host never started.
    pub(crate) fn remove(&mut self, slot: usize) {
        if slot != 0
            && let Some(s) = self.slots.get_mut(slot)
        {
            *s = None;
        }
    }

    /// Sets where the thread in `slot` has its ID cleared when it ends.
    pub(crate) fn set_clear_tid(&mut self, slot: usize, at: u64) {
        if let Some(Some(t)) = self.slots.get_mut(slot) {
            t.clear_tid = at;
        }
    }

    /// The child the thread in `slot` waits for after `vfork`.
    pub(crate) fn vfork_child(&self, slot: usize) -> Option<u8> {
        self.slots
            .get(slot)
            .copied()
            .flatten()
            .and_then(|t| t.vfork_child)
    }

    pub(crate) fn set_vfork_child(&mut self, slot: usize, child: Option<u8>) {
        if let Some(Some(t)) = self.slots.get_mut(slot) {
            t.vfork_child = child;
        }
    }

    /// Removes every thread of process `p`: `me`'s slot is free, and the others' are marked as
    /// ending until the caller has stopped them. Gives those, a bit each.
    pub(crate) fn remove_process(&mut self, p: u8, me: usize) -> u64 {
        let mut stop = 0;
        for (i, s) in self.slots.iter_mut().enumerate() {
            match s {
                Some(t) if t.proc == p && i == me => *s = None,
                Some(t) if t.proc == p => {
                    t.proc = ENDING;
                    stop |= 1 << i;
                }
                _ => {}
            }
        }
        stop
    }

    fn current(&mut self) -> Option<&mut Thread> {
        self.slots[self.current].as_mut()
    }

    /// The signal state of the thread in `slot`.
    pub(crate) fn sig(&mut self, slot: usize) -> Option<&mut crate::signal::ThreadSignals> {
        self.slots.get_mut(slot)?.as_mut().map(|t| &mut t.sig)
    }

    /// The signal state of the thread whose call is answered.
    pub(crate) fn sig_now(&mut self) -> Option<&mut crate::signal::ThreadSignals> {
        let at = self.current;
        self.sig(at)
    }

    /// The slot of the thread with this ID, if it is live.
    pub(crate) fn find(&self, tid: i64) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.is_some_and(|t| t.tid == tid && t.proc != ENDING))
    }

    /// The slots of the live threads of process `p`, a bit each.
    pub(crate) fn slots_of(&self, p: u8) -> u64 {
        let mut bits = 0;
        for (i, s) in self.slots.iter().enumerate() {
            if s.is_some_and(|t| t.proc == p) {
                bits |= 1 << i;
            }
        }
        bits
    }

    /// The thread that called `execve` keeps its ID and forgets its ID word, which belonged to
    /// the program it replaced.
    pub(crate) fn exec(&mut self) {
        if let Some(t) = self.current() {
            t.clear_tid = 0;
        }
    }
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Names the thread whose call is about to be answered, by its slot: slot 0 for the first, and
    /// the [`NewThread::slot`] of each one started. A slot no thread holds answers as no thread.
    pub fn on_thread(&mut self, slot: u32) {
        self.threads.current = (slot as usize).min(MAX_THREADS - 1);
        if self.waiting != 0 {
            self.waiting &= !(1 << self.threads.current);
        }
        if !self.procs.many {
            return;
        }
        if let Some(p) = self
            .threads
            .process_of(self.threads.current)
            .filter(|&p| p != ENDING)
        {
            self.enter_process(usize::from(p));
        }
    }

    /// Whether the thread in `slot` belongs to a process that has ended: it must end
    /// without its call being answered.
    pub fn thread_ending(&self, slot: u32) -> bool {
        self.procs.many && self.threads.process_of(slot as usize) == Some(ENDING)
    }

    /// The threads in `slots`, a bit each, which were ending, have stopped: their slots are free,
    /// and a process that waited for them ends. A thread the host is still starting
    /// keeps its slot: gives those slots, which the caller frees again once the host has
    /// started the thread. Gives 0 when every slot was dealt with.
    pub fn free_slots(&mut self, slots: u64) -> u64 {
        let starting = slots & self.threads.starting;
        let mut freed = 0;
        for (i, s) in self.threads.slots.iter_mut().enumerate() {
            if (slots & !starting) & (1 << i) != 0 && s.is_some_and(|t| t.proc == ENDING) {
                *s = None;
                freed |= 1 << i;
            }
        }
        self.stopped_slots(freed);
        starting
    }

    /// The thread in `slot` is handed to the host to start: until the host says it
    /// runs, a stop of its process leaves its slot taken.
    pub fn thread_starting(&mut self, slot: u32) {
        self.threads.starting |= 1 << slot;
    }

    /// The host started the thread in `slot`. Gives the slot as a bit when its process ended
    /// meanwhile: the caller has the host stop the thread. The slot is freed by
    /// [`Sentry::free_slots`], called again by whoever ended the process. Gives 0 otherwise.
    pub fn thread_started(&mut self, slot: u32) -> u64 {
        self.threads.starting &= !(1 << slot);
        if self.threads.process_of(slot as usize) == Some(ENDING) {
            1 << slot
        } else {
            0
        }
    }

    /// The host could not start the thread in `slot`: the slot is free again.
    pub fn thread_failed(&mut self, slot: u32) {
        self.threads.starting &= !(1 << slot);
        let p = self.threads.process_of(slot as usize);
        if let Some(s) = self.threads.slots.get_mut(slot as usize)
            && slot != 0
        {
            *s = None;
        }
        if p == Some(ENDING) {
            // Its process ended while it started: the end waited for this slot.
            self.stopped_slots(1 << slot);
            return;
        }
        // The first thread of a process `vfork` started: the process is undone.
        if let Some(p) = p.filter(|&p| usize::from(p) != self.procs.cur) {
            self.process_failed(usize::from(p));
        }
    }

    /// How many threads the world runs.
    pub fn threads(&self) -> usize {
        self.threads.live()
    }

    /// How many threads the calling process runs.
    pub(crate) fn process_threads(&self) -> usize {
        self.threads.of_process(self.procs.cur as u8)
    }

    /// The ID of the thread whose call is answered, or 0 when no thread holds the slot.
    fn tid(&mut self) -> i64 {
        self.threads.current().map_or(0, |t| t.tid)
    }

    /// Answers a call about threads or waiting, or `None` when `nr` is not one.
    pub(crate) fn thread_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        let value = match nr {
            nr::GETTID => self.tid(),
            nr::SET_TID_ADDRESS => {
                if let Some(t) = self.threads.current() {
                    t.clear_tid = a[0];
                }
                self.tid()
            }
            nr::CLONE => return Some(self.clone_thread(a[0], a[1], a[2], a[3], a[4])),
            // The C library falls back to `clone` when `clone3` is not there.
            nr::CLONE3 => -errno::ENOSYS,
            nr::EXIT => return Some(self.exit_thread(a[0] as i32)),
            nr::FUTEX => return Some(self.futex(a)),
            nr::NANOSLEEP => return Some(self.sleep(CLOCK_REALTIME, 0, a[0])),
            nr::PPOLL => {
                return Some(self.with_wait_mask(a[3], a[4], |s| {
                    s.with_time_left(a[2], |s| s.ppoll(a[0], a[1], a[2]))
                }));
            }
            nr::PSELECT6 => {
                // The sixth argument names the mask and its size, `{ sigset_t *ss; size_t len; }`.
                let (set, size) = match a[5] {
                    0 => (0, 0),
                    at => match self.mem.bytes(at, 16) {
                        Some(b) => (
                            u64::from_le_bytes(b[..8].try_into().unwrap_or_default()),
                            u64::from_le_bytes(b[8..].try_into().unwrap_or_default()),
                        ),
                        None => return Some(Step::Return(-errno::EFAULT)),
                    },
                };
                return Some(self.with_wait_mask(set, size, |s| {
                    s.with_time_left(a[4], |s| s.pselect6(a[0], [a[1], a[2], a[3]], a[4]))
                }));
            }
            nr::CLOCK_NANOSLEEP => return Some(self.sleep(a[0], a[1], a[2])),
            // Each thread has a vCPU of its own, so giving way gives nothing to another thread.
            nr::SCHED_YIELD => 0,
            // The host schedules each thread's vCPU: every thread is `SCHED_OTHER`, priority 0,
            // and a wish for other CPUs is accepted and changes nothing.
            nr::SCHED_GETSCHEDULER => 0,
            nr::SCHED_GETPARAM => match self.mem.bytes_mut(a[1], 4) {
                Some(out) => {
                    out.fill(0);
                    0
                }
                None => -errno::EFAULT,
            },
            nr::SCHED_SETAFFINITY => 0,
            _ => return None,
        };
        Some(Step::Return(value))
    }

    /// `clone` of a thread: the same memory, descriptors and handlers. A `clone` of a process is
    /// not carried yet.
    fn clone_thread(&mut self, flags: u64, stack: u64, ptid: u64, tls: u64, ctid: u64) -> Step {
        if flags & THREAD_FLAGS != THREAD_FLAGS || flags & !(THREAD_FLAGS | THREAD_OPTIONS) != 0 {
            return Step::Return(-errno::ENOSYS);
        }
        if stack == 0 || !stack.is_multiple_of(16) {
            return Step::Return(-errno::EINVAL);
        }
        let Some(slot) = self.threads.vacant() else {
            return Step::Return(-errno::EAGAIN);
        };
        let tid = self.threads.next_tid;
        // A word the program does not map is not written, and the thread starts all the same, as
        // on Linux.
        for (flag, at) in [(CLONE_PARENT_SETTID, ptid), (CLONE_CHILD_SETTID, ctid)] {
            if flags & flag != 0
                && let Some(out) = self.mem.bytes_mut(at, 4)
            {
                out.copy_from_slice(&(tid as u32).to_le_bytes());
            }
        }
        self.threads.next_tid += 1;
        self.waiting &= !(1 << slot);
        self.threads.slots[slot] = Some(Thread {
            tid,
            proc: self.procs.cur as u8,
            vfork_child: None,
            clear_tid: if flags & CLONE_CHILD_CLEARTID != 0 {
                ctid
            } else {
                0
            },
            sig: crate::signal::ThreadSignals::inheriting(
                self.threads.slots[self.threads.current].map_or(0, |t| t.sig.mask),
            ),
            poll_until: 0,
        });
        Step::Start(NewThread {
            slot: slot as u32,
            tid,
            stack,
            tls: (flags & CLONE_SETTLS != 0).then_some(tls),
            vfork: false,
            space: None,
        })
    }

    /// `exit` of one thread. Its ID word is cleared for whoever joins it; the last thread to end
    /// ends the world, as `exit_group` does.
    fn exit_thread(&mut self, status: i32) -> Step {
        if self.process_threads() <= 1 {
            // The process's last thread: its end is the process's, and PID 1's the
            // world's.
            if self.procs.cur != 0 {
                return self.exit_process(status);
            }
            return Step::Forward {
                nr: nr::EXIT_GROUP,
                args: [status as u64, 0, 0, 0, 0, 0],
            };
        }
        let Some(thread) = self.threads.slots[self.threads.current].take() else {
            return Step::Return(-errno::ESRCH);
        };
        let mut clear_tid = thread.clear_tid;
        // A word the program no longer maps is not cleared, and no one is woken, as on Linux.
        match self.mem.bytes_mut(clear_tid, 4) {
            Some(out) if clear_tid != 0 => out.fill(0),
            _ => clear_tid = 0,
        }
        Step::ExitThread(ThreadExit { status, clear_tid })
    }

    /// The futex: a wait or a wake, private or shared alike; the host keys a wait by the process's
    /// space and the address.
    fn futex(&mut self, a: [u64; 6]) -> Step {
        let (addr, op) = (a[0], a[1]);
        let cmd = op & !(FUTEX_PRIVATE_FLAG | FUTEX_CLOCK_REALTIME);
        let bitset = match cmd {
            FUTEX_WAIT | FUTEX_WAKE => u32::MAX,
            FUTEX_WAIT_BITSET | FUTEX_WAKE_BITSET => a[5] as u32,
            _ => return Step::Return(-errno::ENOSYS),
        };
        if addr % 4 != 0 || bitset == 0 {
            return Step::Return(-errno::EINVAL);
        }
        let Some(word) = self.mem.bytes(addr, 4) else {
            return Step::Return(-errno::EFAULT);
        };
        let now = u32::from_le_bytes(word.try_into().unwrap_or_default());
        match cmd {
            FUTEX_WAKE | FUTEX_WAKE_BITSET => Step::Wake(Wake {
                addr,
                count: (a[2] as u32).min(i32::MAX as u32),
                bitset,
            }),
            _ => {
                let value = a[2] as u32;
                // The word has already changed: no need to ask the host, which checks it again.
                if now != value {
                    return Step::Return(-errno::EAGAIN);
                }
                let timeout_ns = if a[3] == 0 {
                    None
                } else {
                    let clock = if op & FUTEX_CLOCK_REALTIME != 0 {
                        CLOCK_REALTIME
                    } else {
                        1
                    };
                    match self.timeout(a[3], cmd == FUTEX_WAIT_BITSET, clock) {
                        Ok(0) => return Step::Return(-errno::ETIMEDOUT),
                        Ok(ns) => Some(ns),
                        Err(e) => return Step::Return(-e),
                    }
                };
                self.waits(Step::Wait(Wait {
                    addr,
                    value,
                    bitset,
                    timeout_ns,
                }))
            }
        }
    }

    /// `nanosleep` and `clock_nanosleep`: the thread sleeps on the host. A signal cuts it short;
    /// the time left is not written.
    fn sleep(&mut self, clock: u64, flags: u64, req: u64) -> Step {
        if self.clock_of(clock).is_none() || flags & !TIMER_ABSTIME != 0 {
            return Step::Return(-errno::EINVAL);
        }
        match self.timeout(req, flags & TIMER_ABSTIME != 0, clock) {
            Ok(0) => Step::Return(0),
            Ok(ns) => self.waits(Step::Sleep(ns)),
            Err(e) => Step::Return(-e),
        }
    }

    /// `ppoll`: a file or a device reads and writes at once, standard input is a closed pipe
    /// (`POLLHUP`), the output streams take writes, and a pipe, a socket, an event counter and an
    /// epoll set are reported as they are. With nothing ready it waits for a
    /// change until its limit, with its signal mask in place of the thread's.
    fn ppoll(&mut self, fds: u64, nfds: u64, timeout: u64) -> Step {
        const POLLNVAL: u16 = 0x20;
        if nfds > crate::FDS as u64 * 4 {
            return Step::Return(-errno::EINVAL);
        }
        let mut ready = 0i64;
        for i in 0..nfds {
            let at = fds + i * 8;
            let Some(entry) = self.mem.bytes(at, 8) else {
                return Step::Return(-errno::EFAULT);
            };
            let fd = i32::from_le_bytes(entry[..4].try_into().unwrap_or_default());
            let events = u16::from_le_bytes(entry[4..6].try_into().unwrap_or_default());
            let revents = if fd < 0 {
                0
            } else {
                match self.slot(fd as u64) {
                    Err(_) => POLLNVAL,
                    Ok(slot) => self.poll_events(slot, u32::from(events)) as u16,
                }
            };
            ready += i64::from(revents != 0);
            match self.mem.bytes_mut(at + 6, 2) {
                Some(out) => out.copy_from_slice(&revents.to_le_bytes()),
                None => return Step::Return(-errno::EFAULT),
            }
        }
        let limit = match timeout {
            0 => Ok(None),
            at => self.timeout(at, false, 1).map(Some),
        };
        self.poll_answer(ready, limit)
    }

    /// `pselect6`: the descriptors below `nfds` named in each of the three sets, read as `ppoll`
    /// reads them. A set is read ready for `POLLIN`, a hang-up or an error, written
    /// ready for `POLLOUT` or an error, and nothing is ever an exception. A descriptor named and
    /// not open is `EBADF`. The sets are written back only with the answer, so a call that waits
    /// and is asked again reads what the program asked.
    fn pselect6(&mut self, nfds: u64, sets: [u64; 3], timeout: u64) -> Step {
        const WORDS: usize = crate::FDS / 64;
        const READ: u32 = EPOLLIN | EPOLLRDNORM | EPOLLHUP | EPOLLERR;
        const WRITE: u32 = EPOLLOUT | EPOLLWRNORM | EPOLLERR;
        let n = nfds as i64;
        if n < 0 {
            return Step::Return(-errno::EINVAL);
        }
        // Linux reads no more of a set than the process may have descriptors.
        let n = (n as usize).min(crate::FDS);
        let words = n.div_ceil(64);
        // The time is read first, as Linux does.
        let limit = match timeout {
            0 => Ok(None),
            at => self.timeout(at, false, 1).map(Some),
        };
        if let Err(e) = limit {
            return Step::Return(-e);
        }
        let mut asked = [[0u64; WORDS]; 3];
        for (set, at) in asked.iter_mut().zip(sets) {
            if at == 0 {
                continue;
            }
            let Some(bytes) = self.mem.bytes(at, words * 8) else {
                return Step::Return(-errno::EFAULT);
            };
            for (w, b) in set.iter_mut().zip(bytes.as_chunks::<8>().0) {
                *w = u64::from_le_bytes(*b);
            }
        }
        // Bits past `n` in the last word are not asked about.
        if !n.is_multiple_of(64) {
            for set in asked.iter_mut() {
                set[words - 1] &= (1u64 << (n % 64)) - 1;
            }
        }
        let mut found = [[0u64; WORDS]; 3];
        let mut ready = 0i64;
        for w in 0..words {
            let mut any = asked[0][w] | asked[1][w] | asked[2][w];
            while any != 0 {
                let bit = any.trailing_zeros() as usize;
                any &= any - 1;
                let fd = (w * 64 + bit) as u64;
                let slot = match self.slot(fd) {
                    Ok(slot) => slot,
                    Err(_) => return Step::Return(-errno::EBADF),
                };
                let events = self.poll_events(slot, EPOLLIN | EPOLLRDNORM | EPOLLOUT | EPOLLWRNORM);
                for (k, wanted) in [READ, WRITE].into_iter().enumerate() {
                    if asked[k][w] & (1 << bit) != 0 && events & wanted != 0 {
                        found[k][w] |= 1 << bit;
                        ready += 1;
                    }
                }
            }
        }
        let step = self.poll_answer(ready, limit);
        if let Step::Return(v) = step
            && v >= 0
        {
            for (set, at) in found.iter().zip(sets) {
                if at == 0 {
                    continue;
                }
                let Some(out) = self.mem.bytes_mut(at, words * 8) else {
                    return Step::Return(-errno::EFAULT);
                };
                for (b, w) in out.as_chunks_mut::<8>().0.iter_mut().zip(set) {
                    b.copy_from_slice(&w.to_le_bytes());
                }
            }
        }
        step
    }

    /// Runs `ppoll` or `pselect6`, and writes the time its limit at `timeout` had left into it
    /// when the call returns, whatever its answer, as Linux does. A limit the program
    /// cannot write is left as it is, as on Linux.
    fn with_time_left(&mut self, timeout: u64, call: impl FnOnce(&mut Self) -> Step) -> Step {
        if timeout == 0 {
            return call(self);
        }
        let now = self.clock_of(1).unwrap_or(0) as u64;
        let until = match self.poll_until() {
            0 => self
                .timeout(timeout, false, 1)
                .map(|ns| now.saturating_add(ns)),
            kept => Ok(kept),
        };
        let step = call(self);
        if let (Step::Return(_), Ok(until)) = (&step, until) {
            let left = until.saturating_sub(self.clock_of(1).unwrap_or(0) as u64);
            if let Some(out) = self.mem.bytes_mut(timeout, 16) {
                out[..8].copy_from_slice(&(left / NS as u64).to_le_bytes());
                out[8..].copy_from_slice(&(left % NS as u64).to_le_bytes());
            }
        }
        step
    }

    /// The end of a `poll` or an epoll wait that found `ready`: answers them, or, with
    /// none, waits for a change of any pipe or counter until `limit`, from the call's first try
    /// (`None` for ever, `Some(0)` not at all). The call is made again after each wake, and the
    /// time it gives up at is kept in the thread meanwhile.
    pub(crate) fn poll_answer(&mut self, ready: i64, limit: Result<Option<u64>, i64>) -> Step {
        if ready > 0 {
            self.forget_link_interest();
            self.set_poll_until(0);
            return Step::Return(ready);
        }
        let now = self.clock_of(1).unwrap_or(0) as u64;
        let mut until = self.poll_until();
        if until == 0 {
            match limit {
                Ok(None) => {}
                Ok(Some(0)) => return Step::Return(0),
                Ok(Some(ns)) => until = now.saturating_add(ns).max(1),
                Err(e) => return Step::Return(-e),
            }
        }
        if until != 0 && now >= until {
            self.set_poll_until(0);
            return Step::Return(0);
        }
        self.set_poll_until(until);
        let timeout = (until != 0).then(|| until - now);
        // A wait that involves a link also waits on the host's streams.
        let step = match self.poll_has_links() {
            true => self.link_wait(timeout),
            false => self.poll_wait(timeout),
        };
        if matches!(step, Step::Return(_)) {
            self.set_poll_until(0);
        }
        step
    }

    /// The time the current thread's waiting `poll` gives up at, or 0.
    fn poll_until(&self) -> u64 {
        self.threads.slots[self.threads.current].map_or(0, |t| t.poll_until)
    }

    pub(crate) fn set_poll_until(&mut self, until: u64) {
        if let Some(t) = self.threads.slots[self.threads.current].as_mut() {
            t.poll_until = until;
        }
    }

    /// The nanoseconds from now to the `struct timespec` at `at`: a duration, or with `absolute`
    /// a time on `clock`, zero when it has passed. Err is the errno.
    pub(crate) fn timeout(&self, at: u64, absolute: bool, clock: u64) -> Result<u64, i64> {
        let ts = self.mem.bytes(at, 16).ok_or(errno::EFAULT)?;
        let secs = i64::from_le_bytes(ts[..8].try_into().unwrap_or_default());
        let nsec = i64::from_le_bytes(ts[8..].try_into().unwrap_or_default());
        if secs < 0 || !(0..NS).contains(&nsec) {
            return Err(errno::EINVAL);
        }
        let mut ns = secs.saturating_mul(NS).saturating_add(nsec);
        if absolute {
            ns = ns.saturating_sub(self.clock_of(clock).ok_or(errno::EINVAL)?);
        }
        Ok(ns.max(0) as u64)
    }
}
