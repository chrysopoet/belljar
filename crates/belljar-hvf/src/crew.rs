//! What the host keeps for a world's threads (ADR 0030): which vCPUs run, the futex waits and the
//! sleeps, and the world's end, which stops them all. It knows nothing of a hypervisor, so it is
//! tested on every system.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How a futex wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitEnd {
    /// A wake reached it.
    Woken,
    /// The word no longer held the value, so the thread did not sleep.
    Changed,
    /// The time ran out.
    TimedOut,
    /// The word could not be read: the program no longer maps it.
    Unmapped,
    /// The world is ending: the thread stops.
    Ended,
}

struct Waiter {
    id: u64,
    addr: u64,
    bitset: u32,
    woken: bool,
}

struct State<E> {
    /// The vCPUs that run, by thread slot.
    running: Vec<(u32, u64)>,
    waiters: Vec<Waiter>,
    next_id: u64,
    /// How the world ended, once it has: a status, or the error that stopped it.
    end: Option<Result<i32, E>>,
}

/// A world's threads, shared by the host threads that run its vCPUs.
pub struct Crew<E> {
    state: Mutex<State<E>>,
    cond: Condvar,
    /// Set with `end`, so a vCPU's loop asks without the lock.
    ended: AtomicBool,
}

impl<E> Default for Crew<E> {
    fn default() -> Self {
        Crew {
            state: Mutex::new(State {
                running: Vec::new(),
                waiters: Vec::new(),
                next_id: 0,
                end: None,
            }),
            cond: Condvar::new(),
            ended: AtomicBool::new(false),
        }
    }
}

impl<E> Crew<E> {
    fn lock(&self) -> MutexGuard<'_, State<E>> {
        // A host thread that panicked holding the lock leaves the state as it was: each change
        // is one step.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records that `vcpu` runs the thread in `slot`. Gives false, and records nothing, when the
    /// world is already ending: the thread must not start.
    pub fn join(&self, slot: u32, vcpu: u64) -> bool {
        let mut s = self.lock();
        if s.end.is_some() {
            return false;
        }
        s.running.push((slot, vcpu));
        true
    }

    /// Records that the thread in `slot` no longer runs.
    pub fn leave(&self, slot: u32) {
        let mut s = self.lock();
        s.running.retain(|&(t, _)| t != slot);
        drop(s);
        self.cond.notify_all();
    }

    /// Ends the world with `end`, unless it has already ended: every wait and sleep returns, and
    /// no thread starts. Gives the vCPUs that still run, which the caller stops.
    pub fn finish(&self, end: Result<i32, E>) -> Vec<u64> {
        let mut s = self.lock();
        if s.end.is_none() {
            s.end = Some(end);
            self.ended.store(true, Ordering::Release);
        }
        let running = s.running.iter().map(|&(_, v)| v).collect();
        drop(s);
        self.cond.notify_all();
        running
    }

    /// Whether the world is ending.
    pub fn ending(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Waits until the world has ended, then until no thread but `except` runs, calling `stop`
    /// with the vCPUs that still do, every `every`, as one that was not running when it was first
    /// stopped may have started since. Gives how the world ended.
    pub fn wait_end(&self, except: u32, every: Duration, stop: impl Fn(&[u64])) -> Result<i32, E> {
        let mut s = self.lock();
        while s.end.is_none() {
            s = self.cond.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        loop {
            let others: Vec<u64> = s
                .running
                .iter()
                .filter(|&&(t, _)| t != except)
                .map(|&(_, v)| v)
                .collect();
            if others.is_empty() {
                break;
            }
            drop(s);
            stop(&others);
            s = self.lock();
            s = self
                .cond
                .wait_timeout(s, every)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        s.end.take().expect("the end was set above")
    }

    /// A futex wait: when `read` gives `value`, sleeps until a wake on `addr` with a bit in
    /// `bitset`, the timeout, or the world's end. `read` runs under the crew's lock, so a wake made
    /// after the word changed is never missed.
    pub fn wait(
        &self,
        addr: u64,
        value: u32,
        bitset: u32,
        timeout: Option<Duration>,
        read: impl FnOnce() -> Option<u32>,
    ) -> WaitEnd {
        // A timeout past what the clock can count is no limit.
        let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
        let mut s = self.lock();
        if s.end.is_some() {
            return WaitEnd::Ended;
        }
        match read() {
            None => return WaitEnd::Unmapped,
            Some(v) if v != value => return WaitEnd::Changed,
            Some(_) => {}
        }
        let id = s.next_id;
        s.next_id += 1;
        s.waiters.push(Waiter {
            id,
            addr,
            bitset,
            woken: false,
        });
        let end = loop {
            let at = s.waiters.iter().position(|w| w.id == id);
            if at.is_none_or(|i| s.waiters[i].woken) {
                break WaitEnd::Woken;
            }
            if s.end.is_some() {
                break WaitEnd::Ended;
            }
            s = match deadline {
                None => self.cond.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        break WaitEnd::TimedOut;
                    }
                    self.cond
                        .wait_timeout(s, d - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        };
        s.waiters.retain(|w| w.id != id);
        end
    }

    /// A futex wake: up to `count` waits on `addr` with a bit in `bitset`, oldest first. Gives the
    /// number woken.
    pub fn wake(&self, addr: u64, count: u32, bitset: u32) -> u32 {
        let mut s = self.lock();
        let mut woken = 0;
        for w in s.waiters.iter_mut() {
            if woken == count {
                break;
            }
            if !w.woken && w.addr == addr && w.bitset & bitset != 0 {
                w.woken = true;
                woken += 1;
            }
        }
        drop(s);
        if woken > 0 {
            self.cond.notify_all();
        }
        woken
    }

    /// Sleeps for `d`, or until the world's end. Gives false when the world is ending. A time past
    /// what the clock can count lasts until the end.
    pub fn sleep(&self, d: Duration) -> bool {
        let deadline = Instant::now().checked_add(d);
        let mut s = self.lock();
        loop {
            if s.end.is_some() {
                return false;
            }
            s = match deadline {
                None => self.cond.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return true;
                    }
                    self.cond
                        .wait_timeout(s, d - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn a_wait_sleeps_until_a_wake_on_its_word() {
        let crew = Arc::new(Crew::<()>::default());
        let word = Arc::new(AtomicU32::new(0));
        let (c, w) = (crew.clone(), word.clone());
        let waiter = std::thread::spawn(move || {
            c.wait(0x100, 0, u32::MAX, None, || Some(w.load(Ordering::SeqCst)))
        });
        // The wake comes once the waiter is queued: retried until it reaches one.
        word.store(1, Ordering::SeqCst);
        let mut n = 0;
        while n == 0 {
            assert_eq!(
                crew.wake(0x200, 1, u32::MAX),
                0,
                "another word wakes nothing"
            );
            n = crew.wake(0x100, 1, u32::MAX);
            if n == 0 && waiter.is_finished() {
                break;
            }
        }
        let end = waiter.join().unwrap();
        // The waiter either saw the word change first, or slept and was woken.
        assert!(matches!(end, WaitEnd::Woken | WaitEnd::Changed), "{end:?}");
    }

    #[test]
    fn a_changed_word_an_unmapped_word_and_a_timeout_do_not_sleep_forever() {
        let crew = Crew::<()>::default();
        assert_eq!(
            crew.wait(8, 1, u32::MAX, None, || Some(2)),
            WaitEnd::Changed
        );
        assert_eq!(crew.wait(8, 1, u32::MAX, None, || None), WaitEnd::Unmapped);
        let t = Instant::now();
        assert_eq!(
            crew.wait(8, 1, u32::MAX, Some(Duration::from_millis(20)), || Some(1)),
            WaitEnd::TimedOut
        );
        assert!(t.elapsed() >= Duration::from_millis(20));
        assert!(crew.sleep(Duration::from_millis(1)));
    }

    #[test]
    fn a_wake_reaches_only_the_waits_of_its_bitset_and_count() {
        let crew = Arc::new(Crew::<()>::default());
        let spawn = |bitset: u32| {
            let c = crew.clone();
            std::thread::spawn(move || {
                c.wait(4, 0, bitset, Some(Duration::from_secs(5)), || Some(0))
            })
        };
        let (a, b, c) = (spawn(0b01), spawn(0b10), spawn(0b01));
        while crew.lock().waiters.len() < 3 {
            std::thread::yield_now();
        }
        assert_eq!(crew.wake(4, 1, 0b10), 1);
        assert_eq!(b.join().unwrap(), WaitEnd::Woken);
        assert_eq!(crew.wake(4, 5, 0b01), 2);
        assert_eq!(
            (a.join().unwrap(), c.join().unwrap()),
            (WaitEnd::Woken, WaitEnd::Woken)
        );
    }

    #[test]
    fn the_end_stops_every_wait_and_sleep_and_every_start() {
        let crew = Arc::new(Crew::<&'static str>::default());
        assert!(crew.join(0, 10) && crew.join(1, 11));
        let (c1, c2) = (crew.clone(), crew.clone());
        let waiter = std::thread::spawn(move || c1.wait(4, 0, u32::MAX, None, || Some(0)));
        let sleeper = std::thread::spawn(move || c2.sleep(Duration::from_secs(60)));
        while crew.lock().waiters.is_empty() {
            std::thread::yield_now();
        }
        assert!(!crew.ending());
        assert_eq!(crew.finish(Ok(3)), vec![10, 11]);
        assert!(crew.ending());
        assert_eq!(crew.finish(Err("later")).len(), 2, "the first end stays");
        assert_eq!(waiter.join().unwrap(), WaitEnd::Ended);
        assert!(!sleeper.join().unwrap());
        assert!(
            !crew.sleep(Duration::MAX),
            "a sleep without end returns at the end"
        );
        assert!(!crew.join(2, 12), "no thread starts once the world ends");
        // The first thread waits for the others, stopping them until they leave.
        let c = crew.clone();
        let stops = Arc::new(AtomicU32::new(0));
        let s = stops.clone();
        let leaver = std::thread::spawn(move || {
            while s.load(Ordering::SeqCst) == 0 {
                std::thread::yield_now();
            }
            c.leave(1);
        });
        let end = crew.wait_end(0, Duration::from_millis(1), |v| {
            assert_eq!(v, [11]);
            stops.fetch_add(1, Ordering::SeqCst);
        });
        leaver.join().unwrap();
        assert_eq!(end, Ok(3));
    }
}
