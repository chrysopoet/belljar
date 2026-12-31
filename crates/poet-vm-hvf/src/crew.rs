//! What the host keeps for a world's threads: which vCPUs run, the futex waits and the
//! sleeps, and the world's end, which stops them all. It knows nothing of a hypervisor, so it is
//! tested on every system.
//!
//! A deterministic world takes turns (ADR h5d2): one thread runs at a time, and it gives the turn
//! on only where it waits, sleeps or ends. The next is the oldest thread made ready (started,
//! woken or signalled by the one that ran); when none is, the wait or sleep whose time limit is
//! nearest on a clock of the turns' own ends, as if its time ran out. Nothing real-time decides
//! the order, so the same world runs its threads in the same order every time.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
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
    /// A signal was sent to the thread: the wait ends and the sentry looks.
    Interrupted,
}

/// How a sleep ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepEnd {
    /// The time ran out.
    Done,
    /// A signal was sent to the thread.
    Interrupted,
    /// The world is ending, or the thread was stopped.
    Ended,
}

struct Waiter {
    id: u64,
    slot: u32,
    addr: u64,
    bitset: u32,
    woken: bool,
    deadline: Option<Instant>,
    /// How to reach a wait that sleeps outside the crew's condition, such as on the host's
    /// streams: poked whenever the condition would have woken it.
    poke: Option<Arc<dyn Poke>>,
}

/// One parked guest thread. A zero mask denotes a sleep, which no wake can match.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Parked {
    pub slot: u32,
    pub addr: u64,
    pub mask: u32,
    pub remaining: u64,
}

/// A wait that sleeps outside the crew's condition: poked whenever the crew would wake it, so it
/// looks again.
pub trait Poke: Send + Sync {
    /// Makes the sleeping wait look again.
    fn poke(&self);
}

/// The turns of a deterministic world.
#[derive(Default)]
struct Turns {
    /// Completed guest steps in the current turn.
    steps: u32,
    /// The thread whose turn it is.
    holder: Option<u32>,
    /// The threads made ready, oldest first.
    ready: VecDeque<u32>,
    /// The threads that wait or sleep, a bit each.
    blocked: u64,
    /// The waits and sleeps with a time limit: its end on the turns' clock, the order it began
    /// in, and its slot.
    timed: Vec<(u64, u64, u32)>,
    /// The threads whose time limit ended their wait or sleep, a bit each.
    timed_out: u64,
    /// The turns' clock, in nanoseconds: moved to a time limit when one ends a wait.
    now_ns: u64,
    /// The order of the next timed wait.
    next: u64,
}

impl Turns {
    /// Makes `slot` ready: it runs after the threads made ready before it.
    fn ready(&mut self, slot: u32) {
        self.blocked &= !bit(slot);
        self.timed.retain(|&(_, _, t)| t != slot);
        if !self.ready.contains(&slot) {
            self.ready.push_back(slot);
        }
    }

    /// `slot` waits or sleeps, for `limit` nanoseconds when it has one, and gives up its turn.
    fn block(&mut self, slot: u32, limit: Option<u64>) {
        self.blocked |= bit(slot);
        if let Some(ns) = limit {
            let order = self.next;
            self.next += 1;
            self.timed
                .push((self.now_ns.saturating_add(ns), order, slot));
        }
        if self.holder == Some(slot) {
            self.holder = None;
        }
        self.hand_on();
    }

    /// `slot` no longer waits: a wake, a signal or the end of its wait reached it.
    fn unblock(&mut self, slot: u32) {
        self.blocked &= !bit(slot);
        self.timed.retain(|&(_, _, t)| t != slot);
        self.timed_out &= !bit(slot);
    }

    /// `slot` left: it is in no queue, and holds no turn.
    fn leave(&mut self, slot: u32) {
        self.unblock(slot);
        self.ready.retain(|&t| t != slot);
        if self.holder == Some(slot) {
            self.holder = None;
        }
        self.hand_on();
    }

    /// When no thread holds the turn, gives it to the oldest ready one, or else ends the wait
    /// whose time limit is nearest.
    fn hand_on(&mut self) {
        if self.holder.is_some() {
            return;
        }
        self.steps = 0;
        if let Some(slot) = self.ready.pop_front() {
            self.holder = Some(slot);
            return;
        }
        if let Some(&(end, order, slot)) = self.timed.iter().min() {
            self.timed.retain(|&(_, o, _)| o != order);
            self.now_ns = self.now_ns.max(end);
            self.blocked &= !bit(slot);
            self.timed_out |= bit(slot);
            self.holder = Some(slot);
        }
    }
}

struct State<E> {
    /// The vCPUs that run, by thread slot.
    running: Vec<(u32, u64)>,
    waiters: Vec<Waiter>,
    next_id: u64,
    /// How the world ended, once it has: a status, or the error that stopped it.
    end: Option<Result<i32, E>>,
    /// The turns, when the world is deterministic.
    turns: Option<Turns>,
}

/// A world's threads, shared by the host threads that run its vCPUs.
pub struct Crew<E> {
    state: Mutex<State<E>>,
    cond: Condvar,
    /// Set with `end`, so a vCPU's loop asks without the lock.
    ended: AtomicBool,
    /// The slots whose threads are stopped, a bit each: their process ended. Changed
    /// under the lock, and read without it by a vCPU's loop.
    stopped: AtomicU64,
    /// The slots whose waits a signal cuts short, a bit each. Set under the lock, so a
    /// wait that has not begun yet still sees it.
    signalled: AtomicU64,
    // A wait can consume its wake independently of the interrupt at guest entry.
    irqs: AtomicU64,
}

impl<E> Default for Crew<E> {
    fn default() -> Self {
        Crew {
            state: Mutex::new(State {
                running: Vec::new(),
                waiters: Vec::new(),
                next_id: 0,
                end: None,
                turns: None,
            }),
            cond: Condvar::new(),
            ended: AtomicBool::new(false),
            stopped: AtomicU64::new(0),
            signalled: AtomicU64::new(0),
            irqs: AtomicU64::new(0),
        }
    }
}

/// Pokes every wait that sleeps outside the crew's condition, so it looks again.
fn poke_all(waiters: &[Waiter]) {
    for w in waiters {
        if let Some(p) = &w.poke {
            p.poke();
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

    /// Makes the world's threads take turns, before the first of them joins.
    pub fn take_turns(&self) {
        self.lock().turns = Some(Turns::default());
    }

    pub(crate) fn restore_time(&self, now_ns: u64) {
        self.lock().turns = Some(Turns {
            now_ns,
            ..Turns::default()
        });
    }

    pub(crate) fn turn_time(&self) -> Option<u64> {
        self.lock().turns.as_ref().map(|t| t.now_ns)
    }

    pub(crate) fn contended(&self, slot: u32) -> bool {
        self.lock()
            .turns
            .as_ref()
            .is_some_and(|t| t.holder == Some(slot) && !t.ready.is_empty())
    }

    /// Rotate only at a user instruction boundary. A ready sibling goes before the
    /// current thread, and the virtual clock does not advance.
    pub(crate) fn stepped(&self, slot: u32, quantum: u32) {
        let mut s = self.lock();
        let Some(t) = s.turns.as_mut() else { return };
        if t.holder != Some(slot) {
            return;
        }
        t.steps += 1;
        if t.steps == quantum {
            t.holder = None;
            t.ready(slot);
            t.hand_on();
            self.cond.notify_all();
        }
    }

    /// Waits for the turn of the thread in `slot`, when the world takes turns. Returns at once
    /// otherwise, and when the world is ending or the thread was stopped: a stopped thread runs
    /// without the turn, to the place where it leaves.
    pub fn take_turn(&self, slot: u32) {
        let mut s = self.lock();
        loop {
            let Some(turns) = s.turns.as_ref() else {
                return;
            };
            if turns.holder == Some(slot) || s.end.is_some() || self.stopped(slot) {
                return;
            }
            s = self.cond.wait(s).unwrap_or_else(|e| e.into_inner());
        }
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
        self.irqs.fetch_and(!bit(slot), Ordering::AcqRel);
        s.running.push((slot, vcpu));
        // The thread that started it waits for this join, so the order is the starter's.
        if let Some(turns) = s.turns.as_mut().filter(|t| t.blocked & bit(slot) == 0) {
            turns.ready(slot);
            turns.hand_on();
        }
        true
    }

    /// Stops the threads in `slots`, a bit each, whose process ended: their waits and
    /// sleeps return, and `stopped` tells their loops to leave. Calls `stop` with the vCPUs that
    /// still run every `every`, until none does or the world ends, as a vCPU leaves only where it
    /// is safe to (see `stopped`).
    pub fn stop_slots(&self, slots: u64, every: Duration, stop: impl Fn(&[u64])) {
        let mut s = self.lock();
        self.stopped.fetch_or(slots, Ordering::AcqRel);
        self.cond.notify_all();
        poke_all(&s.waiters);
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

    /// A signal was sent to the thread in `slot` while it waits, or is about to: its
    /// wait or sleep ends, as `Interrupted`, once.
    pub fn interrupt(&self, slot: u32) {
        let mut s = self.lock();
        self.signalled.fetch_or(bit(slot), Ordering::AcqRel);
        if let Some(turns) = s.turns.as_mut().filter(|t| t.blocked & bit(slot) != 0) {
            turns.ready(slot);
            turns.hand_on();
        }
        self.cond.notify_all();
        poke_all(&s.waiters);
    }

    /// Cuts short the wait of every thread that runs, as [`Crew::interrupt`] does for one: a signal
    /// from outside the world is for whichever of them the sentry finds it due to. A thread that
    /// is not waiting sees its next wait end at once, a wake its program may see.
    pub fn interrupt_all(&self) {
        let mut s = self.lock();
        let slots = s.running.iter().fold(0, |acc, (slot, _)| acc | bit(*slot));
        self.signalled.fetch_or(slots, Ordering::AcqRel);
        let running: Vec<u32> = s.running.iter().map(|(slot, _)| *slot).collect();
        if let Some(turns) = s.turns.as_mut() {
            for slot in running {
                if turns.blocked & bit(slot) != 0 {
                    turns.ready(slot);
                }
            }
            turns.hand_on();
        }
        self.cond.notify_all();
        poke_all(&s.waiters);
    }

    /// Ask the owner to inject an IRQ. Keep the slot bound to its vCPU through the exit request.
    pub fn request_irq(&self, target: Option<u32>, stop: impl Fn(&[u64])) {
        let s = self.lock();
        for &(slot, vcpu) in &s.running {
            if target.is_none_or(|t| t == slot) {
                self.irqs.fetch_or(bit(slot), Ordering::Release);
                stop(&[vcpu]);
            }
        }
    }

    /// Transfer the pending request to the vCPU owner until the guest acknowledges it.
    pub fn take_irq(&self, slot: u32) -> bool {
        self.irqs.load(Ordering::Acquire) & bit(slot) != 0
            && self.irqs.fetch_and(!bit(slot), Ordering::AcqRel) & bit(slot) != 0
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
        if let Some(turns) = s.turns.as_mut() {
            turns.leave(slot);
        }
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
        poke_all(&s.waiters);
        drop(s);
        self.cond.notify_all();
        running
    }

    /// A futex wait as [`Crew::wait`] makes, whose thread sleeps in `sleep` instead of on the
    /// crew's condition, so it can watch something else too, such as the host's streams. `sleep`
    /// is given the time left (`None` for no limit) and gives whether what it watched is ready;
    /// `poke` must end a `sleep` under way, and the crew pokes it whenever it would wake the wait.
    /// A world that takes turns waits as [`Crew::wait`] does, watching nothing else.
    #[allow(clippy::too_many_arguments)]
    pub fn wait_with(
        &self,
        slot: u32,
        addr: u64,
        value: u32,
        bitset: u32,
        timeout: Option<Duration>,
        read: impl FnOnce() -> Option<u32>,
        poke: Arc<dyn Poke>,
        mut sleep: impl FnMut(Option<Duration>) -> bool,
    ) -> WaitEnd {
        if self.lock().turns.is_some() {
            return self.wait(slot, addr, value, bitset, timeout, read);
        }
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
            slot,
            addr,
            bitset,
            woken: false,
            deadline,
            poke: Some(poke),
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
            let left = match deadline {
                None => None,
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        break WaitEnd::TimedOut;
                    }
                    Some(d - now)
                }
            };
            drop(s);
            let ready = sleep(left);
            s = self.lock();
            if ready {
                break WaitEnd::Woken;
            }
        };
        s.waiters.retain(|w| w.id != id);
        end
    }

    /// The threads that run now: each slot and its vCPU.
    pub fn running(&self) -> Vec<(u32, u64)> {
        self.lock().running.clone()
    }

    /// Stop the crew in the same critical section that checks the queues. Once
    /// the reader owns the pause lock no sibling may return to guest code.
    pub(crate) fn freeze(&self, reader: u32) -> Option<Vec<Parked>> {
        let mut s = self.lock();
        if s.end.is_some()
            || s.turns.as_ref().is_some_and(|t| {
                t.holder != Some(reader)
                    || !t.ready.is_empty()
                    || t.timed_out != 0
                    || s.waiters.iter().any(|w| t.blocked & bit(w.slot) == 0)
            })
            || s.running.len() != s.waiters.len() + 1
            || s.running.iter().any(|&(slot, _)| {
                slot != reader
                    && (self.stopped(slot)
                        || self.signalled.load(Ordering::Acquire) & bit(slot) != 0
                        || !s.waiters.iter().any(|w| w.slot == slot))
            })
            || s.waiters.iter().any(|w| w.woken || w.poke.is_some())
        {
            return None;
        }
        let now = Instant::now();
        let parked = s
            .waiters
            .iter()
            .map(|w| Parked {
                slot: w.slot,
                addr: w.addr,
                mask: w.bitset,
                remaining: if let Some(t) = &s.turns {
                    t.timed
                        .iter()
                        .find(|entry| entry.2 == w.slot)
                        .map_or(u64::MAX, |entry| {
                            entry.0.saturating_sub(t.now_ns).min(u64::MAX - 1)
                        })
                } else {
                    w.deadline.map_or(u64::MAX, |d| {
                        d.saturating_duration_since(now)
                            .as_nanos()
                            .min(u128::from(u64::MAX - 1)) as u64
                    })
                },
            })
            .collect();
        s.end = Some(Ok(0));
        self.ended.store(true, Ordering::Release);
        self.cond.notify_all();
        Some(parked)
    }

    /// Restore the queue in its original order before any guest resumes. The
    /// word was compared at the original wait, so it must not be compared again.
    pub(crate) fn enqueue_saved(&self, parked: Parked) {
        let mut s = self.lock();
        if let Some(turns) = s.turns.as_mut() {
            turns.block(
                parked.slot,
                (parked.remaining != u64::MAX).then_some(parked.remaining),
            );
        }
        let id = s.next_id;
        s.next_id += 1;
        s.waiters.push(Waiter {
            id,
            slot: parked.slot,
            addr: parked.addr,
            bitset: parked.mask,
            woken: false,
            deadline: (parked.remaining != u64::MAX)
                .then(|| Instant::now().checked_add(Duration::from_nanos(parked.remaining)))
                .flatten(),
            poke: None,
        });
    }

    pub(crate) fn resume_saved(&self, slot: u32) -> WaitEnd {
        let s = self.lock();
        let Some(w) = s.waiters.iter().find(|w| w.slot == slot) else {
            return WaitEnd::Ended;
        };
        let (id, deadline) = (w.id, w.deadline);
        self.finish_wait(s, slot, id, deadline)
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
    /// after the word changed is never missed. When the world takes turns, the timeout is the
    /// turns' (see the module), and the thread gives up its turn while it waits.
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
            slot,
            addr,
            bitset,
            woken: false,
            deadline,
            poke: None,
        });
        if let Some(t) = s.turns.as_mut() {
            t.block(
                slot,
                timeout.map(|d| d.as_nanos().min(u128::from(u64::MAX)) as u64),
            );
            self.cond.notify_all();
        }
        self.finish_wait(s, slot, id, deadline)
    }

    fn finish_wait<'a>(
        &'a self,
        mut s: MutexGuard<'a, State<E>>,
        slot: u32,
        id: u64,
        deadline: Option<Instant>,
    ) -> WaitEnd {
        let turns = s.turns.is_some();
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
            if s.turns
                .as_ref()
                .is_some_and(|t| t.timed_out & bit(slot) != 0)
            {
                break WaitEnd::TimedOut;
            }
            s = match deadline.filter(|_| !turns) {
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
        if let Some(t) = s.turns.as_mut() {
            t.unblock(slot);
        }
        end
    }

    /// A futex wake: up to `count` waits on `addr` with a bit in `bitset`, oldest first. Gives the
    /// number woken.
    pub fn wake(&self, addr: u64, count: u32, bitset: u32) -> u32 {
        let mut s = self.lock();
        let mut woken = 0;
        let State { waiters, turns, .. } = &mut *s;
        for w in waiters.iter_mut() {
            if woken == count {
                break;
            }
            if !w.woken && w.addr == addr && w.bitset & bitset != 0 {
                w.woken = true;
                woken += 1;
                if let Some(p) = &w.poke {
                    p.poke();
                }
                if let Some(t) = turns.as_mut() {
                    t.ready(w.slot);
                }
            }
        }
        if let Some(t) = turns.as_mut() {
            t.hand_on();
        }
        drop(s);
        if woken > 0 {
            self.cond.notify_all();
        }
        woken
    }

    /// Sleeps for `d`, or until the world's end, the thread in `slot` is stopped, or a signal is
    /// sent to it. A time past what the clock can count lasts until one of those. When the world
    /// takes turns, the sleep is on the turns' clock and gives up the turn (see the module).
    pub fn sleep(&self, slot: u32, d: Duration) -> SleepEnd {
        let deadline = Instant::now().checked_add(d);
        let mut s = self.lock();
        let id = s.next_id;
        s.next_id += 1;
        s.waiters.push(Waiter {
            id,
            slot,
            addr: 0,
            bitset: 0,
            woken: false,
            deadline,
            poke: None,
        });
        let turns = s.turns.is_some();
        if let Some(t) = s.turns.as_mut() {
            t.block(
                slot,
                deadline.map(|_| d.as_nanos().min(u128::from(u64::MAX)) as u64),
            );
            self.cond.notify_all();
        }
        let end = loop {
            if s.end.is_some() || self.stopped(slot) {
                break SleepEnd::Ended;
            }
            if self.take_signalled(slot) {
                break SleepEnd::Interrupted;
            }
            if s.turns
                .as_ref()
                .is_some_and(|t| t.timed_out & bit(slot) != 0)
            {
                break SleepEnd::Done;
            }
            s = match deadline.filter(|_| !turns) {
                None => self.cond.wait(s).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let now = Instant::now();
                    if now >= d {
                        break SleepEnd::Done;
                    }
                    self.cond
                        .wait_timeout(s, d - now)
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                }
            };
        };
        s.waiters.retain(|w| w.id != id);
        if let Some(t) = s.turns.as_mut() {
            t.unblock(slot);
        }
        end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn a_ready_thread_and_the_holder_both_prevent_a_jump_to_the_next_deadline() {
        let mut turns = Turns::default();
        turns.ready(0);
        turns.ready(1);
        turns.hand_on();
        turns.block(0, Some(100));
        assert_eq!((turns.holder, turns.now_ns), (Some(1), 0));
        turns.block(1, Some(1));
        assert_eq!((turns.holder, turns.now_ns), (Some(1), 1));
        turns.unblock(1);
        turns.hand_on();
        assert_eq!((turns.holder, turns.now_ns), (Some(1), 1));
        turns.block(1, None);
        assert_eq!((turns.holder, turns.now_ns), (Some(0), 100));
    }

    #[test]
    fn restored_queue_keeps_order_and_a_wake_before_resume() {
        let crew = Crew::<()>::default();
        for slot in 0..3 {
            assert!(crew.join(slot, u64::from(slot)));
        }
        assert!(crew.freeze(0).is_none());
        for slot in [2, 1] {
            crew.enqueue_saved(Parked {
                slot,
                addr: 8,
                mask: 1,
                remaining: u64::MAX,
            });
        }
        let saved = crew.freeze(0).unwrap();
        assert_eq!(saved.iter().map(|w| w.slot).collect::<Vec<_>>(), [2, 1]);
        let clone = Crew::<()>::default();
        for wait in saved {
            clone.enqueue_saved(wait);
        }
        assert_eq!(clone.wake(8, 1, 1), 1);
        assert!(clone.lock().waiters.iter().any(|w| w.slot == 2 && w.woken));
        assert_eq!(clone.resume_saved(2), WaitEnd::Woken);
        assert_eq!(clone.wake(8, 1, 1), 1);
        assert_eq!(clone.resume_saved(1), WaitEnd::Woken);
        clone.enqueue_saved(Parked {
            slot: 1,
            addr: 0,
            mask: 0,
            remaining: 0,
        });
        assert_eq!(clone.resume_saved(1), WaitEnd::TimedOut);
    }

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

    /// Stopping a process's threads ends their waits and sleeps, and waits until their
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

    /// A signal ends one wait or sleep of its thread, once, and only that thread's; one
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

    /// A thread of a world that takes turns: waits for its turn, runs `body`, and leaves.
    fn turn_thread(
        crew: &Arc<Crew<()>>,
        slot: u32,
        log: &Arc<Mutex<Vec<u32>>>,
        body: impl FnOnce(&Crew<()>) + Send + 'static,
    ) -> std::thread::JoinHandle<()> {
        let (crew, log) = (crew.clone(), log.clone());
        std::thread::spawn(move || {
            crew.take_turn(slot);
            body(&crew);
            crew.take_turn(slot);
            log.lock().unwrap().push(slot);
            crew.leave(slot);
        })
    }

    #[test]
    fn turns_run_threads_in_the_order_they_were_made_ready_and_sleeps_on_their_own_clock() {
        for _ in 0..20 {
            let crew = Arc::new(Crew::<()>::default());
            crew.take_turns();
            assert!(crew.join(0, 100));
            crew.take_turn(0);
            for slot in 1..=3 {
                assert!(crew.join(slot, 100 + u64::from(slot)));
            }
            let log = Arc::new(Mutex::new(Vec::new()));
            // Each sleeps a time the reverse of its start: the nearest limit ends first.
            let ms = [0, 30, 10, 20];
            let threads: Vec<_> = (1..=3u32)
                .map(|slot| {
                    let d = Duration::from_millis(ms[slot as usize]);
                    turn_thread(&crew, slot, &log, move |c| {
                        assert_eq!(c.sleep(slot, d), SleepEnd::Done);
                    })
                })
                .collect();
            // The first thread gives up its turn for a long sleep, so the others run and sleep,
            // and each ends at its own limit, never at the clock on the wall.
            let start = Instant::now();
            assert_eq!(crew.sleep(0, Duration::from_secs(60)), SleepEnd::Done);
            for t in threads {
                t.join().unwrap();
            }
            assert_eq!(*log.lock().unwrap(), vec![2, 3, 1]);
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "no sleep is real"
            );
        }
    }

    #[test]
    fn a_woken_thread_runs_after_the_one_that_woke_it_gives_up_its_turn() {
        for _ in 0..20 {
            let crew = Arc::new(Crew::<()>::default());
            crew.take_turns();
            assert!(crew.join(0, 100));
            crew.take_turn(0);
            assert!(crew.join(1, 101));
            assert!(crew.join(2, 102));
            let log = Arc::new(Mutex::new(Vec::new()));
            // Thread 1 waits on a word with no limit; thread 2 waits with a limit that ends.
            let one = turn_thread(&crew, 1, &log, |c| {
                assert_eq!(
                    c.wait(1, 0x10, 0, u32::MAX, None, || Some(0)),
                    WaitEnd::Woken
                );
            });
            let two = turn_thread(&crew, 2, &log, |c| {
                let limit = Some(Duration::from_secs(5));
                assert_eq!(
                    c.wait(2, 0x20, 0, u32::MAX, limit, || Some(0)),
                    WaitEnd::TimedOut
                );
            });
            // Thread 0 lets both block, then wakes thread 1 and ends: 1 runs before 2's limit.
            assert_eq!(crew.sleep(0, Duration::from_millis(1)), SleepEnd::Done);
            while crew.wake(0x10, 1, u32::MAX) == 0 {
                // Thread 1 has not begun its wait yet: thread 0 sleeps again, on the turns' clock.
                assert_eq!(crew.sleep(0, Duration::from_millis(1)), SleepEnd::Done);
            }
            crew.leave(0);
            one.join().unwrap();
            two.join().unwrap();
            assert_eq!(*log.lock().unwrap(), vec![1, 2]);
        }
    }
}
