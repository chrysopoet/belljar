//! The threads of a world's process (ADR 0030): `clone` of a thread, its ID and its end, and the
//! calls that wait (the futex and the sleeps). The sentry decides each one here; a call that must
//! block, or start a vCPU, is a [`Step`] the caller carries out on the host, after it has let go
//! of the sentry, so a thread that waits never holds up another.

use crate::{Memory, Sentry, Slot, Step, errno, nr, process::PID};

/// The most threads a world runs at once: the vCPUs a VM may have.
pub const MAX_THREADS: usize = 64;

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
const TIMER_ABSTIME: u64 = 1;
const NS: i64 = 1_000_000_000;

/// A thread the caller starts on a new vCPU: the thread's slot and ID, and the stack and the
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
    /// Where the thread's ID is cleared, and a waiter woken, when it ends.
    clear_tid: u64,
}

/// The world's threads by slot. Slot 0 is the first thread, whose ID is the process's.
pub(crate) struct Threads {
    slots: [Option<Thread>; MAX_THREADS],
    current: usize,
    next_tid: i64,
}

impl Threads {
    pub(crate) const fn new() -> Threads {
        let mut slots = [None; MAX_THREADS];
        slots[0] = Some(Thread {
            tid: PID,
            clear_tid: 0,
        });
        Threads {
            slots,
            current: 0,
            next_tid: PID + 1,
        }
    }

    /// The slot of the thread whose call is being answered.
    pub(crate) fn slot(&self) -> usize {
        self.current
    }

    fn live(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    fn current(&mut self) -> Option<&mut Thread> {
        self.slots[self.current].as_mut()
    }

    /// The thread that called `execve` keeps its ID and forgets its ID word, which belonged to
    /// the program it replaced (ADR 0032).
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
    }

    /// The host could not start the thread in `slot`: the slot is free again.
    pub fn thread_failed(&mut self, slot: u32) {
        if let Some(s) = self.threads.slots.get_mut(slot as usize)
            && slot != 0
        {
            *s = None;
        }
    }

    /// How many threads the world runs.
    pub fn threads(&self) -> usize {
        self.threads.live()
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
            nr::PPOLL => return Some(self.ppoll(a[0], a[1], a[2])),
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
    /// not carried yet (ADR 0028, step 3).
    fn clone_thread(&mut self, flags: u64, stack: u64, ptid: u64, tls: u64, ctid: u64) -> Step {
        if flags & THREAD_FLAGS != THREAD_FLAGS || flags & !(THREAD_FLAGS | THREAD_OPTIONS) != 0 {
            return Step::Return(-errno::ENOSYS);
        }
        if stack == 0 || stack % 16 != 0 {
            return Step::Return(-errno::EINVAL);
        }
        let Some(slot) = self.threads.slots.iter().position(Option::is_none) else {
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
        self.threads.slots[slot] = Some(Thread {
            tid,
            clear_tid: if flags & CLONE_CHILD_CLEARTID != 0 {
                ctid
            } else {
                0
            },
        });
        Step::Start(NewThread {
            slot: slot as u32,
            tid,
            stack,
            tls: (flags & CLONE_SETTLS != 0).then_some(tls),
        })
    }

    /// `exit` of one thread. Its ID word is cleared for whoever joins it; the last thread to end
    /// ends the world, as `exit_group` does.
    fn exit_thread(&mut self, status: i32) -> Step {
        let Some(thread) = self.threads.slots[self.threads.current].take() else {
            return Step::Return(-errno::ESRCH);
        };
        if self.threads.live() == 0 {
            return Step::Forward {
                nr: nr::EXIT_GROUP,
                args: [status as u64, 0, 0, 0, 0, 0],
            };
        }
        let mut clear_tid = thread.clear_tid;
        // A word the program no longer maps is not cleared, and no one is woken, as on Linux.
        match self.mem.bytes_mut(clear_tid, 4) {
            Some(out) if clear_tid != 0 => out.fill(0),
            _ => clear_tid = 0,
        }
        Step::ExitThread(ThreadExit { status, clear_tid })
    }

    /// The futex: a wait or a wake, private or shared alike, as a world is one process.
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
                Step::Wait(Wait {
                    addr,
                    value,
                    bitset,
                    timeout_ns,
                })
            }
        }
    }

    /// `nanosleep` and `clock_nanosleep`: the thread sleeps on the host. A sleep is never cut
    /// short, as no signal reaches a world yet, so the time left is not written.
    fn sleep(&mut self, clock: u64, flags: u64, req: u64) -> Step {
        if self.clock_of(clock).is_none() || flags & !TIMER_ABSTIME != 0 {
            return Step::Return(-errno::EINVAL);
        }
        match self.timeout(req, flags & TIMER_ABSTIME != 0, clock) {
            Ok(0) => Step::Return(0),
            Ok(ns) => Step::Sleep(ns),
            Err(e) => Step::Return(-e),
        }
    }

    /// `ppoll`: a file or a device reads and writes at once, standard input is a closed pipe
    /// (`POLLHUP`), the output streams take writes, and a pipe is reported as it is (ADR 0033).
    /// The answer does not wait for a pipe: when nothing is ready it is a sleep for the timeout,
    /// as waking on a pipe's change is the `poll` ADR's. The signal mask is not used, as no signal
    /// reaches a world.
    fn ppoll(&mut self, fds: u64, nfds: u64, timeout: u64) -> Step {
        const POLLIN: u16 = 0x1;
        const POLLOUT: u16 = 0x4;
        const POLLERR: u16 = 0x8;
        const POLLHUP: u16 = 0x10;
        const POLLNVAL: u16 = 0x20;
        const POLLRDNORM: u16 = 0x40;
        const POLLWRNORM: u16 = 0x100;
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
                    Ok(Slot::Stream(0)) => POLLHUP,
                    Ok(Slot::Stream(_)) => events & (POLLOUT | POLLWRNORM),
                    Ok(Slot::Pipe { pipe, write }) => {
                        let (readable, writable, broken) =
                            self.pipe_events(usize::from(pipe), write);
                        let mut r = 0;
                        if readable {
                            r |= events & (POLLIN | POLLRDNORM);
                        }
                        if writable {
                            r |= events & (POLLOUT | POLLWRNORM);
                        }
                        match (broken, write) {
                            (true, true) => r | POLLERR,
                            (true, false) => r | POLLHUP,
                            _ => r,
                        }
                    }
                    _ => events & (POLLIN | POLLOUT | POLLRDNORM | POLLWRNORM),
                }
            };
            ready += i64::from(revents != 0);
            match self.mem.bytes_mut(at + 6, 2) {
                Some(out) => out.copy_from_slice(&revents.to_le_bytes()),
                None => return Step::Return(-errno::EFAULT),
            }
        }
        if ready > 0 {
            return Step::Return(ready);
        }
        if timeout == 0 {
            // No limit, and nothing will become ready: the thread sleeps until the world ends.
            return Step::Sleep(u64::MAX);
        }
        match self.timeout(timeout, false, 1) {
            Ok(0) => Step::Return(0),
            Ok(ns) => Step::Sleep(ns),
            Err(e) => Step::Return(-e),
        }
    }

    /// The nanoseconds from now to the `struct timespec` at `at`: a duration, or with `absolute`
    /// a time on `clock`, zero when it has passed. Err is the errno.
    fn timeout(&self, at: u64, absolute: bool, clock: u64) -> Result<u64, i64> {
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
