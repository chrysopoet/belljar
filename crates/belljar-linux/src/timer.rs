//! A process's real-time interval timer: `setitimer` and `getitimer` for `ITIMER_REAL`, which
//! `alarm` is built on. Its `SIGALRM` comes at the first call any thread of the world makes after
//! the timer's time, and a thread that waits waits no longer than the world's next timer
//! ([`Sentry::alarm_ticks`]), so a timer ends a blocked call as a signal sent to it does.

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
/// No timer is set: the world's next timer, and the word the caller reads.
pub(crate) const NONE: u64 = u64::MAX;

/// The timer of one process: when it next fires, on the world's monotonic clock, in nanoseconds
/// (0 for none), and its interval (0 for once).
#[derive(Clone, Copy, Default)]
pub(crate) struct Alarm {
    pub(crate) at: u64,
    pub(crate) every: u64,
}

/// Whether `nr` is a timer call.
pub(crate) fn is_timer_call(nr: u64) -> bool {
    nr == nr::SETITIMER || nr == nr::GETITIMER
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

/// Writes nanoseconds as a `struct timeval`, rounded up to a microsecond so a timer that runs
/// never reads as stopped.
fn put_timeval(out: &mut [u8], at: usize, ns: u64) {
    let us = ns.div_ceil(NS_PER_US);
    put_u64(out, at, us / US_PER_S);
    put_u64(out, at + 8, us % US_PER_S);
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// The world's monotonic clock now, in nanoseconds since the run's start.
    fn monotonic_ns(&self) -> u64 {
        let clock = self.clock;
        let ticks = u128::from(self.now.saturating_sub(clock.start));
        (ticks * 1_000_000_000 / u128::from(clock.frequency.max(1))).min(u128::from(NONE - 1))
            as u64
    }

    /// Answers `setitimer` or `getitimer`, or `None` when `nr` is neither. A timer of processor
    /// time goes to the host, which does not answer it, so the world says which call it lacks.
    pub(crate) fn timer_call(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        if !is_timer_call(nr) {
            return None;
        }
        if a[0] != ITIMER_REAL {
            return Some(if a[0] <= ITIMER_PROF {
                Step::Forward { nr, args: a }
            } else {
                Step::Return(-errno::EINVAL)
            });
        }
        Some(Step::Return(match nr {
            nr::GETITIMER => self.getitimer(a[1]),
            _ => self.setitimer(a[1], a[2]),
        }))
    }

    /// Writes the calling process's timer at `at` as a `struct itimerval`: its interval, then the
    /// time left.
    fn write_alarm(&mut self, at: u64) -> i64 {
        let alarm = self.sigs[self.procs.cur].alarm;
        let left = match alarm.at {
            0 => 0,
            when => when.saturating_sub(self.monotonic_ns()).max(1),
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

    /// Sets the world's next timer from every running process's, and the word the caller reads.
    pub(crate) fn plan_alarms(&mut self) {
        let mut next = NONE;
        for (p, proc) in self.procs.procs.iter().enumerate() {
            let at = self.sigs[p].alarm.at;
            if proc.state == crate::proc::State::Running && at != 0 {
                next = next.min(at);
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

    /// Fires every timer whose time has come, at the counter given by [`Sentry::at`]: `SIGALRM` to
    /// its process, which a waiting thread of the process is cut short for, and the timer set
    /// again for its interval or stopped. Costs one test when no timer is due.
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
            let alarm = self.sigs[p].alarm;
            if self.procs.procs[p].state != crate::proc::State::Running
                || alarm.at == 0
                || alarm.at > now
            {
                continue;
            }
            self.sigs[p].alarm.at = match alarm.every {
                0 => 0,
                // Expiries missed while nothing called are one signal, as a standard signal does
                // not queue.
                every => now + every - (now - alarm.at) % every,
            };
            self.post(p, SIGALRM, SI_KERNEL);
        }
        self.plan_alarms();
    }
}
