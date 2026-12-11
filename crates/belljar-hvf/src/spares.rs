//! Kept vCPUs (ADR 0036): host threads that each own one vCPU and wait for a thread of a world to
//! run, so a thread's start takes a vCPU made earlier instead of making one and destroying it at
//! its end. Hypervisor.framework lets only the host thread that made a vCPU run or destroy it, so a
//! vCPU is kept with its thread. Each pair made and destroyed grows the process's page tables, and
//! they are never given back (ADR 0036, Context).
//!
//! It knows nothing of a hypervisor: what a spare owns is a type parameter, made and unmade by the
//! caller's functions on the spare's own thread, so it is tested on every system.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

/// Work for a spare: runs on the spare's thread with what it owns.
pub type Job<V> = Box<dyn FnOnce(&mut V) + Send + 'static>;

/// Why a job was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Every spare the limit allows is busy, and none came free in time.
    Busy,
    /// A new spare could not be made: its thread did not start, or `make` gave nothing.
    NotMade,
}

struct State<V> {
    /// Jobs given and not yet taken by a waiting spare.
    queue: VecDeque<Job<V>>,
    /// Spares waiting for a job, less the jobs in `queue`.
    idle: usize,
    /// Spares alive.
    alive: usize,
    /// Set by `drop`: every spare ends once its job is done.
    closing: bool,
}

struct Inner<V> {
    state: Mutex<State<V>>,
    /// Signalled when a job is queued or the spares close.
    work: Condvar,
    /// Signalled when a spare starts to wait.
    free: Condvar,
}

impl<V> Inner<V> {
    fn lock(&self) -> MutexGuard<'_, State<V>> {
        // A job runs outside the lock, so a panic never leaves the state half changed.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Kept host threads, each with what `make` gave it on that thread.
pub struct Spares<V: 'static> {
    inner: Arc<Inner<V>>,
    limit: usize,
    make: fn() -> Option<V>,
    unmake: fn(V),
    threads: Mutex<Vec<JoinHandle<()>>>,
    /// How long `run` waits for a spare at the limit to come free.
    wait: Duration,
}

impl<V: 'static> Spares<V> {
    /// Spares up to `limit` alive at once; each is made by `make` on its own thread when no spare
    /// waits, and `unmake` takes what it owns when the spares are dropped.
    pub fn new(limit: usize, make: fn() -> Option<V>, unmake: fn(V)) -> Spares<V> {
        Spares {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    queue: VecDeque::new(),
                    idle: 0,
                    alive: 0,
                    closing: false,
                }),
                work: Condvar::new(),
                free: Condvar::new(),
            }),
            limit,
            make,
            unmake,
            threads: Mutex::new(Vec::new()),
            wait: Duration::from_secs(10),
        }
    }

    /// The same, with `run` waiting `wait` at the limit (for tests).
    pub fn with_wait(mut self, wait: Duration) -> Spares<V> {
        self.wait = wait;
        self
    }

    /// The spares alive: made and not yet unmade.
    pub fn alive(&self) -> usize {
        self.inner.lock().alive
    }

    /// Runs `job` on a waiting spare, or on a new one when none waits and the limit allows. At
    /// the limit, waits for a spare to come free: a thread of a world that ended lets go of its
    /// spare at once after.
    pub fn run(&self, job: Job<V>) -> Result<(), Refused> {
        let mut state = self.inner.lock();
        loop {
            if state.idle > 0 {
                state.idle -= 1;
                state.queue.push_back(job);
                self.inner.work.notify_one();
                return Ok(());
            }
            if state.alive < self.limit {
                state.alive += 1;
                drop(state);
                return self.start(job);
            }
            let (s, timeout) = self
                .inner
                .free
                .wait_timeout(state, self.wait)
                .unwrap_or_else(|e| e.into_inner());
            state = s;
            if timeout.timed_out() && state.idle == 0 {
                return Err(Refused::Busy);
            }
        }
    }

    /// Starts a spare's thread, which makes what it owns, runs `job`, then waits for more.
    fn start(&self, job: Job<V>) -> Result<(), Refused> {
        let inner = self.inner.clone();
        let (make, unmake) = (self.make, self.unmake);
        let (tx, rx) = std::sync::mpsc::channel::<bool>();
        let spawned = std::thread::Builder::new()
            .name("belljar-vcpu".into())
            .spawn(move || {
                let Some(mut owned) = make() else {
                    inner.lock().alive -= 1;
                    let _ = tx.send(false);
                    return;
                };
                let _ = tx.send(true);
                let mut next = Some(job);
                while let Some(job) = next.take() {
                    // A job that panics leaves the spare as it was; the next job sets it up.
                    let _ =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut owned)));
                    let mut state = inner.lock();
                    state.idle += 1;
                    inner.free.notify_one();
                    loop {
                        if let Some(j) = state.queue.pop_front() {
                            next = Some(j);
                            break;
                        }
                        if state.closing {
                            state.idle -= 1;
                            break;
                        }
                        state = inner.work.wait(state).unwrap_or_else(|e| e.into_inner());
                    }
                }
                unmake(owned);
                inner.lock().alive -= 1;
            });
        match spawned {
            Ok(handle) => {
                self.threads
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(handle);
                if rx.recv() == Ok(true) {
                    Ok(())
                } else {
                    Err(Refused::NotMade)
                }
            }
            Err(_) => {
                self.inner.lock().alive -= 1;
                Err(Refused::NotMade)
            }
        }
    }
}

impl<V: 'static> Drop for Spares<V> {
    /// Ends every spare once its job is done, and waits for each to unmake what it owns.
    fn drop(&mut self) {
        self.inner.lock().closing = true;
        self.inner.work.notify_all();
        let threads = std::mem::take(&mut *self.threads.lock().unwrap_or_else(|e| e.into_inner()));
        for t in threads {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    static MADE: AtomicUsize = AtomicUsize::new(0);
    static UNMADE: AtomicUsize = AtomicUsize::new(0);
    static TEST: Mutex<()> = Mutex::new(());

    fn make() -> Option<usize> {
        Some(MADE.fetch_add(1, Ordering::SeqCst))
    }
    fn unmake(_: usize) {
        UNMADE.fetch_add(1, Ordering::SeqCst);
    }
    fn refuse() -> Option<usize> {
        None
    }

    fn counted() -> MutexGuard<'static, ()> {
        let g = TEST.lock().unwrap_or_else(|e| e.into_inner());
        MADE.store(0, Ordering::SeqCst);
        UNMADE.store(0, Ordering::SeqCst);
        g
    }

    /// Runs a job and waits for it, giving what the spare owned.
    fn run_and_wait(s: &Spares<usize>) -> usize {
        let (tx, rx) = mpsc::channel();
        s.run(Box::new(move |v: &mut usize| tx.send(*v).unwrap()))
            .unwrap();
        rx.recv().unwrap()
    }

    /// Waits until a spare waits again after its job.
    fn settle(s: &Spares<usize>) {
        for _ in 0..1000 {
            if s.inner.lock().idle > 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("no spare came free");
    }

    #[test]
    fn jobs_in_turn_reuse_one_spare() {
        let _g = counted();
        let s = Spares::new(4, make, unmake);
        for _ in 0..100 {
            assert_eq!(run_and_wait(&s), 0);
            settle(&s);
        }
        assert_eq!(MADE.load(Ordering::SeqCst), 1);
        assert_eq!(s.alive(), 1);
        drop(s);
        assert_eq!(UNMADE.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn jobs_at_once_make_a_spare_each_up_to_the_limit() {
        let _g = counted();
        let s = Spares::new(3, make, unmake);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (tx, rx) = mpsc::channel();
        for _ in 0..3 {
            let (gate, tx) = (gate.clone(), tx.clone());
            s.run(Box::new(move |v: &mut usize| {
                tx.send(*v).unwrap();
                let (m, c) = &*gate;
                let mut open = m.lock().unwrap();
                while !*open {
                    open = c.wait(open).unwrap();
                }
            }))
            .unwrap();
        }
        let mut seen: Vec<usize> = (0..3).map(|_| rx.recv().unwrap()).collect();
        seen.sort();
        assert_eq!(seen, vec![0, 1, 2]);
        assert_eq!(s.alive(), 3);
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        drop(s);
        assert_eq!(UNMADE.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn at_the_limit_a_job_waits_for_a_spare_to_come_free() {
        let _g = counted();
        let s = Spares::new(1, make, unmake);
        let (tx, rx) = mpsc::channel::<()>();
        s.run(Box::new(move |_: &mut usize| {
            rx.recv().unwrap();
        }))
        .unwrap();
        let s = Arc::new(s);
        let waiter = {
            let s = s.clone();
            std::thread::spawn(move || run_and_wait(&s))
        };
        std::thread::sleep(Duration::from_millis(20));
        tx.send(()).unwrap();
        assert_eq!(waiter.join().unwrap(), 0);
        assert_eq!(MADE.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn at_the_limit_a_job_is_refused_when_no_spare_comes_free() {
        let _g = counted();
        let s = Spares::new(1, make, unmake).with_wait(Duration::from_millis(20));
        let (tx, rx) = mpsc::channel::<()>();
        s.run(Box::new(move |_: &mut usize| {
            rx.recv().unwrap();
        }))
        .unwrap();
        assert_eq!(s.run(Box::new(|_: &mut usize| {})), Err(Refused::Busy));
        tx.send(()).unwrap();
    }

    #[test]
    fn a_spare_that_cannot_be_made_refuses_and_is_not_counted() {
        let _g = counted();
        let s = Spares::new(2, refuse, unmake);
        assert_eq!(s.run(Box::new(|_: &mut usize| {})), Err(Refused::NotMade));
        assert_eq!(s.alive(), 0);
    }

    #[test]
    fn a_job_that_panics_leaves_its_spare_for_the_next() {
        let _g = counted();
        let s = Spares::new(1, make, unmake);
        s.run(Box::new(|_: &mut usize| panic!("a job's panic")))
            .unwrap();
        settle(&s);
        assert_eq!(run_and_wait(&s), 0);
        assert_eq!(MADE.load(Ordering::SeqCst), 1);
    }
}
