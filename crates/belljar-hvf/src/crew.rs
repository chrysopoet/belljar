//! What the host keeps for a world's threads (ADR 0030): which vCPUs run, the futex waits and the
//! sleeps, and the world's end, which stops them all. It knows nothing of a hypervisor, so it is
//! tested on every system.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
    /// A signal was sent to the thread (ADR 0039): the wait ends and the sentry looks.
    Interrupted,
}

/// How a sleep ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepEnd {
    /// The time ran out.
    Done,
    /// A signal was sent to the thread (ADR 0039).
    Interrupted,
    /// The world is ending, or the thread was stopped.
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
    /// The slots whose threads are stopped, a bit each: their process ended (ADR 0034). Changed
    /// under the lock, and read without it by a vCPU's loop.
    stopped: AtomicU64,
    /// The slots whose waits a signal cuts short, a bit each (ADR 0039). Set under the lock, so a
    /// wait that has not begun yet still sees it.
    signalled: AtomicU64,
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
            stopped: AtomicU64::new(0),
            signalled: AtomicU64::new(0),
        }
    }
}

/// The bit of `slot` in a set of slots.
fn bit(slot: u32) -> u64 {
    1u64.checked_shl(slot).unwrap_or(0)
}

impl<E> Crew<E> {
    fn lock(&self) -> MutexGuard<'_, State<E>> {
        // A host thread that panicked holding the lock leaves the state as it was: each change
        // is one step.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Records that `vcpu` runs the thread in `slot`, once the vCPU that ran the slot before has
    /// left: an ended thread lets go of its slot just before it leaves, and the two must not share
    /// the slot's sentry stack. Gives false, and records nothing, when the world is already
    /// ending: the thread must not start.
    pub fn join(&self, slot: u32, vcpu: u64) -> bool {
        let mut s = self.lock();
        while s.end.is_none() && s.running.iter().any(|&(t, _)| t == slot) {
            s = self.cond.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if s.end.is_some() {
            return false;
        }
        self.stopped.fetch_and(!bit(slot), Ordering::AcqRel);
        self.signalled.fetch_and(!bit(slot), Ordering::AcqRel);
        s.running.push((slot, vcpu));
        true
    }

    /// Stops the threads in `slots`, a bit each, whose process ended (ADR 0034): their waits and
    /// sleeps return, and `stopped` tells their loops to leave. Calls `stop` with the vCPUs that
    /// still run every `every`, until none does or the world ends, as a vCPU leaves only where it
    /// is safe to (see `stopped`).
    pub fn stop_slots(&self, slots: u64, every: Duration, stop: impl Fn(&[u64])) {
        let mut s = self.lock();
        self.stopped.fetch_or(slots, Ordering::AcqRel);
        self.cond.notify_all();
        // The vCPUs that run those slots now: a slot taken again later is another thread's.
        let stopped: Vec<(u32, u64)> = s
            .running
            .iter()
            .filter(|&&(t, _)| slots & bit(t) != 0)
            .copied()
            .collect();
        loop {
            let still: Vec<u64> = stopped
                .iter()
                .filter(|run| s.running.contains(run))
                .map(|&(_, v)| v)
                .collect();
            if still.is_empty() || s.end.is_some() {
                return;
            }
            drop(s);
            stop(&still);
            s = self.lock();
            s = self
                .cond
                .wait_timeout(s, every)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    /// A signal was sent to the thread in `slot` while it waits, or is about to (ADR 0039): its
    /// wait or sleep ends, as `Interrupted`, once.
    pub fn interrupt(&self, slot: u32) {
        let _s = self.lock();
        self.signalled.fetch_or(bit(slot), Ordering::AcqRel);
        self.cond.notify_all();
    }

    /// Whether a signal was sent to the thread in `slot`; clears it.
    fn take_signalled(&self, slot: u32) -> bool {
        self.signalled.fetch_and(!bit(slot), Ordering::AcqRel) & bit(slot) != 0
    }

    /// Whether the thread in `slot` was stopped: its loop leaves when its vCPU is in the program
    /// or waits on the host, never while it runs the sentry, which may hold the sentry's lock.
    pub fn stopped(&self, slot: u32) -> bool {
        self.stopped.load(Ordering::Acquire) & bit(slot) != 0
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

    /// The threads that run now: each slot and its vCPU.
    pub fn running(&self) -> Vec<(u32, u64)> {
        self.lock().running.clone()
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
        slot: u32,
        addr: u64,
        value: u32,
        bitset: u32,
        timeout: Option<Duration>,
        read: impl FnOnce() -> Option<u32>,
    ) -> WaitEnd {
        // A timeout past what the clock can count is no limit.
        let deadline = timeout.and_then(|t| Instant::now().checked_add(t));
        let mut s = self.lock();
        if s.end.is_some() || self.stopped(slot) {
            return WaitEnd::Ended;
        }
        if self.take_signalled(slot) {
            return WaitEnd::Interrupted;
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
            if s.end.is_some() || self.stopped(slot) {
                break WaitEnd::Ended;
            }
            if self.take_signalled(slot) {
                break WaitEnd::Interrupted;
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

    /// Sleeps for `d`, or until the world's end, the thread in `slot` is stopped, or a signal is
    /// sent to it. A time past what the clock can count lasts until one of those.
    pub fn sleep(&self, slot: u32, d: Duration) -> SleepEnd {
        let deadline = Instant::now().checked_add(d);
        let mut s = self.lock();
        loop {
            if s.end.is_some() || self.stopped(slot) {
                return SleepEnd::Ended;
            }
            if self.take_signalled(slot) {
                return SleepEnd::Interrupted;
            }
            s = match deadline {
                None => self.cond.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        return SleepEnd::Done;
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
            c.wait(1, 0x100, 0, u32::MAX, None, || {
                Some(w.load(Ordering::SeqCst))
            })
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
            crew.wait(1, 8, 1, u32::MAX, None, || Some(2)),
            WaitEnd::Changed
        );
        assert_eq!(
            crew.wait(1, 8, 1, u32::MAX, None, || None),
            WaitEnd::Unmapped
        );
        let t = Instant::now();
        assert_eq!(
            crew.wait(1, 8, 1, u32::MAX, Some(Duration::from_millis(20)), || Some(
                1
            )),
            WaitEnd::TimedOut
        );
        assert!(t.elapsed() >= Duration::from_millis(20));
        assert_eq!(crew.sleep(1, Duration::from_millis(1)), SleepEnd::Done);
    }

    #[test]
    fn a_wake_reaches_only_the_waits_of_its_bitset_and_count() {
        let crew = Arc::new(Crew::<()>::default());
        let spawn = |bitset: u32| {
            let c = crew.clone();
            std::thread::spawn(move || {
                c.wait(1, 4, 0, bitset, Some(Duration::from_secs(5)), || Some(0))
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
        let waiter = std::thread::spawn(move || c1.wait(1, 4, 0, u32::MAX, None, || Some(0)));
        let sleeper = std::thread::spawn(move || c2.sleep(1, Duration::from_secs(60)));
        while crew.lock().waiters.is_empty() {
            std::thread::yield_now();
        }
        assert!(!crew.ending());
        assert_eq!(crew.finish(Ok(3)), vec![10, 11]);
        assert!(crew.ending());
        assert_eq!(crew.finish(Err("later")).len(), 2, "the first end stays");
        assert_eq!(waiter.join().unwrap(), WaitEnd::Ended);
        assert_eq!(sleeper.join().unwrap(), SleepEnd::Ended);
        assert_eq!(
            crew.sleep(1, Duration::MAX),
            SleepEnd::Ended,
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

    /// ADR 0034: stopping a process's threads ends their waits and sleeps, and waits until their
    /// vCPUs have left; a new thread takes a slot only once the old one has left it.
    #[test]
    fn stopped_slots_end_their_waits_and_a_slot_is_taken_again_after_it_is_left() {
        let crew: Arc<Crew<()>> = Arc::new(Crew::default());
        assert!(crew.join(2, 20) && crew.join(3, 30) && crew.join(4, 40));
        let (c1, c2) = (crew.clone(), crew.clone());
        let waiter = std::thread::spawn(move || c1.wait(2, 4, 0, u32::MAX, None, || Some(0)));
        let sleeper = std::thread::spawn(move || c2.sleep(3, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(20));
        let stopper = {
            let c = crew.clone();
            std::thread::spawn(move || {
                let asked = std::sync::Mutex::new(Vec::new());
                c.stop_slots(0b1100, Duration::from_millis(5), |v| {
                    asked.lock().unwrap().extend_from_slice(v)
                });
                asked.into_inner().unwrap()
            })
        };
        assert_eq!(waiter.join().unwrap(), WaitEnd::Ended);
        assert_eq!(sleeper.join().unwrap(), SleepEnd::Ended);
        assert!(crew.stopped(2) && crew.stopped(3) && !crew.stopped(4));
        // A new thread for slot 2 waits until the stopped one leaves.
        let starter = {
            let c = crew.clone();
            std::thread::spawn(move || c.join(2, 21))
        };
        std::thread::sleep(Duration::from_millis(20));
        assert!(!starter.is_finished(), "slot 2 is still run");
        crew.leave(2);
        crew.leave(3);
        let asked = stopper.join().unwrap();
        assert!(!asked.is_empty() && asked.iter().all(|v| *v == 20 || *v == 30));
        assert!(starter.join().unwrap());
        assert!(!crew.stopped(2), "the new thread is not stopped");
        // The other process's thread was not touched.
        assert_eq!(crew.sleep(4, Duration::from_millis(1)), SleepEnd::Done);
    }

    /// ADR 0039: a signal ends one wait or sleep of its thread, once, and only that thread's; one
    /// sent before the wait begins is not lost.
    #[test]
    fn an_interrupt_ends_the_wait_or_sleep_of_its_thread_once() {
        let crew: Arc<Crew<()>> = Arc::new(Crew::default());
        assert!(crew.join(1, 10) && crew.join(2, 20));
        let (c1, c2) = (crew.clone(), crew.clone());
        let waiter = std::thread::spawn(move || c1.wait(1, 4, 0, u32::MAX, None, || Some(0)));
        let sleeper = std::thread::spawn(move || c2.sleep(2, Duration::from_secs(60)));
        while crew.lock().waiters.is_empty() {
            std::thread::yield_now();
        }
        crew.interrupt(1);
        assert_eq!(waiter.join().unwrap(), WaitEnd::Interrupted);
        assert!(!sleeper.is_finished(), "another thread's sleep goes on");
        crew.interrupt(2);
        assert_eq!(sleeper.join().unwrap(), SleepEnd::Interrupted);
        // Once: the next wait is a wait again.
        assert_eq!(
            crew.wait(1, 4, 0, u32::MAX, Some(Duration::from_millis(5)), || Some(
                0
            )),
            WaitEnd::TimedOut
        );
        // Sent before the wait begins, it ends the wait at once.
        crew.interrupt(1);
        assert_eq!(
            crew.wait(1, 4, 0, u32::MAX, None, || Some(0)),
            WaitEnd::Interrupted
        );
        crew.interrupt(2);
        assert_eq!(
            crew.sleep(2, Duration::from_secs(60)),
            SleepEnd::Interrupted
        );
    }
}
