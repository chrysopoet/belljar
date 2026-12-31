//! A process's timers. Its real-time interval timer: `setitimer` and `getitimer` for
//! `ITIMER_REAL`, which `alarm` is built on. Its POSIX timers: `timer_create`, `timer_settime`,
//! `timer_gettime`, `timer_getoverrun` and `timer_delete` on the real-time, monotonic, boot-time
//! and TAI clocks, which coreutils' `timeout` is built on. A timer's signal comes at the first
//! call any thread of the world makes after the timer's time, and a thread that waits waits no
//! longer than the world's next timer ([`Sentry::alarm_ticks`]), so a timer ends a blocked call as
//! a signal sent to it does.

use crate::process::{
    CLOCK_BOOTTIME, CLOCK_MONOTONIC, CLOCK_MONOTONIC_COARSE, CLOCK_MONOTONIC_RAW,
    CLOCK_PROCESS_CPUTIME_ID, CLOCK_REALTIME, CLOCK_REALTIME_COARSE, CLOCK_TAI,
    CLOCK_THREAD_CPUTIME_ID,
};
use crate::thread::TIMER_ABSTIME;
use crate::{Memory, Sentry, Step, errno, nr, put_u64};
use core::sync::atomic::Ordering;

/// `ITIMER_REAL`: the only timer a world counts, as it counts no time a process spends.
const ITIMER_REAL: u64 = 0;
/// `ITIMER_VIRTUAL` and `ITIMER_PROF`: Linux's timers of a process's own processor time.
const ITIMER_PROF: u64 = 2;
const SIGALRM: u64 = 14;
/// `SI_KERNEL`, the code of a timer's `SIGALRM`.
const SI_KERNEL: i32 = 0x80;
const NS_PER_US: u64 = 1_000;
const US_PER_S: u64 = 1_000_000;
const NS_PER_S: u64 = 1_000_000_000;
/// No timer is set: the world's next timer, and the word the caller reads.
pub(crate) const NONE: u64 = u64::MAX;

/// The POSIX timers a process may have at once; one more is `EAGAIN`.
pub(crate) const TIMERS: usize = 16;
/// The alarm clocks, which need a real-time clock device to wake a machine: a world has none.
const CLOCK_REALTIME_ALARM: u64 = 8;
const CLOCK_BOOTTIME_ALARM: u64 = 9;
/// A negative clock whose low bits are `CLOCKFD` is a clock device's descriptor; any other
/// negative clock is a process's or a thread's processor time.
const CLOCKFD: i32 = 3;
const CLOCKFD_MASK: i32 = 7;
/// `sigev_notify`: a signal to the process, none, a thread the C library starts (a signal to the
/// process, for the kernel), and a signal to one thread (with `SIGEV_SIGNAL`, which is 0).
const SIGEV_SIGNAL: i32 = 0;
const SIGEV_NONE: i32 = 1;
const SIGEV_THREAD: i32 = 2;
const SIGEV_THREAD_ID: i32 = 4;
/// `struct sigevent`.
const SIGEV_SIZE: usize = 64;

/// What a POSIX timer does when it fires. `FREE`, an entry no timer holds, is 0, so a table of
/// zeroes is a table of free entries.
const FREE: u8 = 0;
/// Its signal goes to the process.
const TO_PROCESS: u8 = 1;
/// Its signal goes to one thread of the process.
const TO_THREAD: u8 = 2;
/// It sends nothing; `timer_gettime` reads it.
const QUIET: u8 = 3;

/// A timer's next expiry, on the world's monotonic clock, in nanoseconds (0 for none), and its
/// interval (0 for once).
#[derive(Clone, Copy, Default)]
pub(crate) struct Alarm {
    pub(crate) at: u64,
    pub(crate) every: u64,
}

/// One POSIX timer of a process, by its ID, the index of its entry.
#[derive(Clone, Copy)]
pub(crate) struct PosixTimer {
    alarm: Alarm,
    /// The `sigval` its signal carries.
    value: u64,
    /// The thread its signal goes to, for [`TO_THREAD`].
    tid: i32,
    /// The overrun of its latest signal, which `timer_getoverrun` gives.
    overrun: i32,
    /// [`FREE`], [`TO_PROCESS`], [`TO_THREAD`] or [`QUIET`].
    notify: u8,
    signo: u8,
    /// Its clock, which an absolute time is read on.
    clock: u8,
}

impl PosixTimer {
    /// No timer.
    pub(crate) const FREE: PosixTimer = PosixTimer {
        alarm: Alarm { at: 0, every: 0 },
        value: 0,
        tid: 0,
        overrun: 0,
        notify: FREE,
        signo: 0,
        clock: 0,
    };

    /// Whether it sends a signal when it fires.
    fn signals(&self) -> bool {
        self.notify == TO_PROCESS || self.notify == TO_THREAD
    }
}

/// How `timer_create` takes a clock.
enum TimerClock {
    /// A clock the world counts.
    World,
    /// A clock of processor time, which the world does not count: the host refuses the call, so
    /// the world says which call it lacks, as for `ITIMER_PROF`.
    Processor,
    /// Linux's own refusal, the errno.
    Refused(i64),
}

/// How `timer_create` takes clock `id`, a C `int`.
fn timer_clock(id: i32) -> TimerClock {
    if id < 0 {
        return if id & CLOCKFD_MASK == CLOCKFD {
            TimerClock::Refused(errno::ENOTSUP)
        } else {
            TimerClock::Processor
        };
    }
    match id as u64 {
        CLOCK_REALTIME | CLOCK_MONOTONIC | CLOCK_BOOTTIME | CLOCK_TAI => TimerClock::World,
        CLOCK_PROCESS_CPUTIME_ID | CLOCK_THREAD_CPUTIME_ID => TimerClock::Processor,
        // Clocks Linux reads but sets no timer on, and the alarm clocks.
        CLOCK_MONOTONIC_RAW
        | CLOCK_REALTIME_COARSE
        | CLOCK_MONOTONIC_COARSE
        | CLOCK_REALTIME_ALARM
        | CLOCK_BOOTTIME_ALARM => TimerClock::Refused(errno::ENOTSUP),
        _ => TimerClock::Refused(errno::EINVAL),
    }
}

/// Whether `nr` is a timer call.
pub(crate) fn is_timer_call(nr: u64) -> bool {
    matches!(
        nr,
        nr::SETITIMER
            | nr::GETITIMER
            | nr::TIMER_CREATE
            | nr::TIMER_GETTIME
            | nr::TIMER_GETOVERRUN
            | nr::TIMER_SETTIME
            | nr::TIMER_DELETE
    )
}

/// Reads a `struct timeval` (seconds, microseconds) as nanoseconds; `None` when it is not one.
fn timeval_ns(b: &[u8]) -> Option<u64> {
    let secs = i64::from_le_bytes(b[..8].try_into().ok()?);
    let us = i64::from_le_bytes(b[8..16].try_into().ok()?);
    if secs < 0 || !(0..US_PER_S as i64).contains(&us) {
        return None;
    }
    (secs as u64)
        .checked_mul(US_PER_S)?
        .checked_add(us as u64)?
        .checked_mul(NS_PER_US)
}

/// Reads a `struct timespec` (seconds, nanoseconds) as nanoseconds, a time too far to count
/// being the farthest; `None` when it is not one.
fn timespec_ns(b: &[u8]) -> Option<u64> {
    let secs = i64::from_le_bytes(b[..8].try_into().ok()?);
    let ns = i64::from_le_bytes(b[8..16].try_into().ok()?);
    if secs < 0 || !(0..NS_PER_S as i64).contains(&ns) {
        return None;
    }
    Some(
        (secs as u64)
            .saturating_mul(NS_PER_S)
            .saturating_add(ns as u64),
    )
}

/// Writes nanoseconds as a `struct timeval`, cut to a microsecond as Linux cuts it.
fn put_timeval(out: &mut [u8], at: usize, ns: u64) {
    let us = ns / NS_PER_US;
    put_u64(out, at, us / US_PER_S);
    put_u64(out, at + 8, us % US_PER_S);
}

/// Writes nanoseconds as a `struct timespec`.
fn put_timespec(out: &mut [u8], at: usize, ns: u64) {
    put_u64(out, at, ns / NS_PER_S);
    put_u64(out, at + 8, ns % NS_PER_S);
}

/// A timer due at `now`: its next expiry (0 for none) and how many expiries have come.
fn next_expiry(alarm: Alarm, now: u64) -> (u64, u64) {
    match alarm.every {
        0 => (0, 1),
        every => {
            let expiries = (now - alarm.at) / every + 1;
            (
                alarm.at.saturating_add(expiries.saturating_mul(every)),
                expiries,
            )
        }
    }
}

/// `n` as an overrun, at most `DELAYTIMER_MAX`, `i32::MAX` on Linux.
fn overrun_of(n: u64) -> i32 {
    n.min(i32::MAX as u64) as i32
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// The world's monotonic clock now, in nanoseconds since the run's start.
    fn monotonic_ns(&self) -> u64 {
        let clock = self.clock;
        let ticks = u128::from(self.now.saturating_sub(clock.start));
        (ticks * 1_000_000_000 / u128::from(clock.frequency.max(1))).min(u128::from(NONE - 1))
            as u64
    }

    /// Answers a timer call, or `None` when `nr` is none. A timer of processor time goes to the
    /// host, which does not answer it, so the world says which call it lacks.
    pub(crate) fn timer_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        if !is_timer_call(nr) {
            return None;
        }
        Some(match nr {
            nr::GETITIMER | nr::SETITIMER => self.itimer_call(nr, a),
            nr::TIMER_CREATE => match timer_clock(a[0] as i32) {
                TimerClock::World => Step::Return(self.timer_create(a[0] as u8, a[1], a[2])),
                TimerClock::Processor => Step::Forward { nr, args: a },
                TimerClock::Refused(e) => Step::Return(-e),
            },
            nr::TIMER_SETTIME => Step::Return(self.timer_settime(a[0], a[1], a[2], a[3])),
            nr::TIMER_GETTIME => Step::Return(self.timer_gettime(a[0], a[1])),
            nr::TIMER_GETOVERRUN => Step::Return(self.timer_getoverrun(a[0])),
            _ => Step::Return(self.timer_delete(a[0])),
        })
    }

    /// Answers `setitimer` or `getitimer`.
    fn itimer_call(&mut self, nr: u64, a: [u64; 6]) -> Step {
        if a[0] != ITIMER_REAL {
            return if a[0] <= ITIMER_PROF {
                Step::Forward { nr, args: a }
            } else {
                Step::Return(-errno::EINVAL)
            };
        }
        Step::Return(match nr {
            nr::GETITIMER => self.getitimer(a[1]),
            _ => self.setitimer(a[1], a[2]),
        })
    }

    /// Writes the calling process's timer at `at` as a `struct itimerval`: its interval, then the
    /// time left, at least a microsecond while it runs so it never reads as stopped.
    fn write_alarm(&mut self, at: u64) -> i64 {
        let alarm = self.sigs[self.procs.cur].alarm;
        let left = match alarm.at {
            0 => 0,
            when => when.saturating_sub(self.monotonic_ns()).max(NS_PER_US),
        };
        let Some(out) = self.mem.bytes_mut(at, 32) else {
            return -errno::EFAULT;
        };
        put_timeval(out, 0, alarm.every);
        put_timeval(out, 16, left);
        0
    }

    fn getitimer(&mut self, out: u64) -> i64 {
        self.write_alarm(out)
    }

    /// `setitimer(ITIMER_REAL, new, old)`: `old`, when given, gets the timer as it was; `new` sets
    /// it, a time of zero (or no `new`) stopping it. A field out of range is `EINVAL`.
    fn setitimer(&mut self, new: u64, old: u64) -> i64 {
        let set = match new {
            0 => Alarm::default(),
            at => {
                let Some(b) = self.mem.bytes(at, 32) else {
                    return -errno::EFAULT;
                };
                let (Some(every), Some(value)) = (timeval_ns(&b[..16]), timeval_ns(&b[16..32]))
                else {
                    return -errno::EINVAL;
                };
                match value {
                    0 => Alarm::default(),
                    value => Alarm {
                        at: self.monotonic_ns().saturating_add(value).max(1),
                        every,
                    },
                }
            }
        };
        if old != 0 {
            let r = self.write_alarm(old);
            if r != 0 {
                return r;
            }
        }
        self.sigs[self.procs.cur].alarm = set;
        self.plan_alarms();
        0
    }

    /// `timer_create(clock, sevp, timerid)` on a clock the world counts: a new timer of the
    /// calling process, unset, its ID written at `out`. With no `sevp` it sends `SIGALRM` to the
    /// process with its ID as the `sigval`. A `sevp` that names no signal, no way to notify or no
    /// thread of the process is `EINVAL`; a process with every timer taken gets `EAGAIN`.
    fn timer_create(&mut self, clock: u8, sevp: u64, out: u64) -> i64 {
        let p = self.procs.cur;
        let Some(id) = self.sigs[p].timers.iter().position(|t| t.notify == FREE) else {
            return -errno::EAGAIN;
        };
        let mut timer = PosixTimer {
            notify: TO_PROCESS,
            signo: SIGALRM as u8,
            value: id as u64,
            clock,
            ..PosixTimer::FREE
        };
        if sevp != 0 {
            let Some(b) = self.mem.bytes(sevp, SIGEV_SIZE) else {
                return -errno::EFAULT;
            };
            let word = |at: usize| i32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            let (signo, notify, tid) = (word(8), word(12), word(16));
            let mut value = [0; 8];
            value.copy_from_slice(&b[..8]);
            timer.value = u64::from_le_bytes(value);
            let signal = (1..=crate::signal::NSIG as i32).contains(&signo);
            timer.signo = if signal { signo as u8 } else { 0 };
            timer.notify = match notify {
                SIGEV_SIGNAL | SIGEV_THREAD if signal => TO_PROCESS,
                SIGEV_NONE => QUIET,
                SIGEV_THREAD_ID if signal && self.thread_of(tid, p).is_some() => {
                    timer.tid = tid;
                    TO_THREAD
                }
                _ => return -errno::EINVAL,
            };
        }
        let Some(o) = self.mem.bytes_mut(out, 4) else {
            return -errno::EFAULT;
        };
        o.copy_from_slice(&(id as i32).to_le_bytes());
        self.sigs[p].timers[id] = timer;
        0
    }

    /// The slot of thread `tid` when it is a live thread of process `p`.
    fn thread_of(&self, tid: i32, p: usize) -> Option<usize> {
        self.threads
            .find(i64::from(tid))
            .filter(|&s| self.threads.process_of(s) == Some(p as u8))
    }

    /// The calling process's timer with ID `id` (a C `int`), if it has one.
    fn timer_id(&self, id: u64) -> Option<usize> {
        usize::try_from(id as i32)
            .ok()
            .filter(|&i| i < TIMERS && self.sigs[self.procs.cur].timers[i].notify != FREE)
    }

    /// Timer `i` of the calling process: its interval and the time left (0 when unset). A timer
    /// that sends nothing is moved on to its next expiry here, as nothing fires it.
    fn timer_left(&mut self, i: usize) -> (u64, u64) {
        let now = self.monotonic_ns();
        let t = &mut self.sigs[self.procs.cur].timers[i];
        if t.notify == QUIET && t.alarm.at != 0 && t.alarm.at <= now {
            t.alarm.at = next_expiry(t.alarm, now).0;
        }
        let left = match t.alarm.at {
            0 => 0,
            at => at.saturating_sub(now).max(1),
        };
        (t.alarm.every, left)
    }

    /// Writes timer `i` of the calling process at `out` as a `struct itimerspec`: its interval,
    /// then the time left.
    fn write_timer(&mut self, i: usize, out: u64) -> i64 {
        let (every, left) = self.timer_left(i);
        let Some(o) = self.mem.bytes_mut(out, 32) else {
            return -errno::EFAULT;
        };
        put_timespec(o, 0, every);
        put_timespec(o, 16, left);
        0
    }

    /// `timer_settime(timerid, flags, new, old)`: sets the timer from `new`, a time of zero
    /// stopping it; with `TIMER_ABSTIME` the time is one on the timer's clock, and a time passed
    /// fires it at once. `old`, when given, gets the timer as it was. No `new`, a field out of
    /// range or no such timer is `EINVAL`.
    fn timer_settime(&mut self, id: u64, flags: u64, new: u64, old: u64) -> i64 {
        if new == 0 {
            return -errno::EINVAL;
        }
        let Some(b) = self.mem.bytes(new, 32) else {
            return -errno::EFAULT;
        };
        let (Some(every), Some(value)) = (timespec_ns(&b[..16]), timespec_ns(&b[16..32])) else {
            return -errno::EINVAL;
        };
        let Some(i) = self.timer_id(id) else {
            return -errno::EINVAL;
        };
        let was = self.timer_left(i);
        let p = self.procs.cur;
        let clock = u64::from(self.sigs[p].timers[i].clock);
        let alarm = match value {
            0 => Alarm::default(),
            value => {
                let after = if flags & TIMER_ABSTIME != 0 {
                    value.saturating_sub(self.clock_of(clock).unwrap_or(0).max(0) as u64)
                } else {
                    value
                };
                Alarm {
                    at: self.monotonic_ns().saturating_add(after).max(1),
                    every,
                }
            }
        };
        let t = &mut self.sigs[p].timers[i];
        t.alarm = alarm;
        t.overrun = 0;
        self.plan_alarms();
        // As on Linux, the timer is set even when the old value cannot be written.
        if old != 0 {
            let Some(o) = self.mem.bytes_mut(old, 32) else {
                return -errno::EFAULT;
            };
            put_timespec(o, 0, was.0);
            put_timespec(o, 16, was.1);
        }
        0
    }

    /// `timer_gettime(timerid, value)`.
    fn timer_gettime(&mut self, id: u64, out: u64) -> i64 {
        match self.timer_id(id) {
            Some(i) => self.write_timer(i, out),
            None => -errno::EINVAL,
        }
    }

    /// `timer_getoverrun(timerid)`: the expiries its latest signal stands for, less one.
    fn timer_getoverrun(&mut self, id: u64) -> i64 {
        match self.timer_id(id) {
            Some(i) => i64::from(self.sigs[self.procs.cur].timers[i].overrun),
            None => -errno::EINVAL,
        }
    }

    /// `timer_delete(timerid)`: a signal it sent that is still pending stays pending.
    fn timer_delete(&mut self, id: u64) -> i64 {
        let Some(i) = self.timer_id(id) else {
            return -errno::EINVAL;
        };
        self.sigs[self.procs.cur].timers[i] = PosixTimer::FREE;
        self.plan_alarms();
        0
    }

    /// Sets the world's next timer from every running process's, and the word the caller reads.
    pub(crate) fn plan_alarms(&mut self) {
        let mut next = NONE;
        for (p, proc) in self.procs.procs.iter().enumerate() {
            if proc.state != crate::proc::State::Running {
                continue;
            }
            let sigs = &self.sigs[p];
            if sigs.alarm.at != 0 {
                next = next.min(sigs.alarm.at);
            }
            for t in &sigs.timers {
                if t.signals() && t.alarm.at != 0 {
                    next = next.min(t.alarm.at);
                }
            }
        }
        self.next_alarm = next;
        if let Some(word) = self.alarm_word {
            word.store(self.alarm_ticks(), Ordering::Release);
        }
    }

    /// The guest counter at the world's next timer, or `u64::MAX` when no process has one. A
    /// thread that waits wakes by then and calls [`Sentry::fire_alarms`].
    pub fn alarm_ticks(&self) -> u64 {
        if self.next_alarm == NONE {
            return NONE;
        }
        let clock = self.clock;
        // Rounded up, so the clock reads the timer's time once the counter is there.
        let ticks = (u128::from(self.next_alarm) * u128::from(clock.frequency.max(1)))
            .div_ceil(1_000_000_000);
        (u128::from(clock.start) + ticks).min(u128::from(NONE - 1)) as u64
    }

    /// Fires every timer whose time has come, at the counter given by [`Sentry::at`]: its signal
    /// to its process or thread, which a waiting thread of the process is cut short for, and the
    /// timer set again for its interval or stopped. Costs one test when no timer is due.
    #[inline]
    pub fn fire_alarms(&mut self) {
        if self.next_alarm != NONE && self.monotonic_ns() >= self.next_alarm {
            self.fire_alarms_slow();
        }
    }

    /// The calling thread waits on the host again: a wait that the world's next timer ended found
    /// no signal due for it. A signal sent to it then cuts the wait short, as for any wait.
    pub fn waits_again(&mut self) {
        self.waiting |= 1 << self.threads.slot();
    }

    fn fire_alarms_slow(&mut self) {
        let now = self.monotonic_ns();
        for p in 0..crate::proc::MAX_PROCS {
            if self.procs.procs[p].state != crate::proc::State::Running {
                continue;
            }
            let alarm = self.sigs[p].alarm;
            if alarm.at != 0 && alarm.at <= now {
                // Expiries missed while nothing called are one signal, as a standard signal does
                // not queue.
                self.sigs[p].alarm.at = next_expiry(alarm, now).0;
                self.post(p, SIGALRM, SI_KERNEL);
            }
            for i in 0..TIMERS {
                let t = self.sigs[p].timers[i];
                if t.signals() && t.alarm.at != 0 && t.alarm.at <= now {
                    let (at, expiries) = next_expiry(t.alarm, now);
                    self.sigs[p].timers[i].alarm.at = at;
                    self.fire_timer(p, i, t, expiries);
                }
            }
        }
        self.plan_alarms();
    }

    /// Sends the signal of timer `i` of process `p`, `expiries` times due. While its last signal
    /// is pending, the expiries add to that signal's overrun instead; one sent anew stands for
    /// them all, its overrun being the rest. A signal for a thread that has ended is dropped.
    fn fire_timer(&mut self, p: usize, i: usize, t: PosixTimer, expiries: u64) {
        let (sig, id) = (u64::from(t.signo), i as i32);
        let overrun = match self.add_overrun(p, sig, id, expiries) {
            Some(overrun) => overrun,
            None => {
                let thread = match t.notify {
                    TO_THREAD => match self.thread_of(t.tid, p) {
                        Some(slot) => Some(slot),
                        None => return,
                    },
                    _ => None,
                };
                let overrun = overrun_of(expiries - 1);
                self.post_timer(p, thread, sig, id, overrun, t.value);
                overrun
            }
        };
        self.sigs[p].timers[i].overrun = overrun;
    }
}
