//! The host's answer to the ring (ADR 0021, ADR 0018): a thread that serves the sentry's writes
//! while a burst lasts, and parks after the spin time, so an idle world costs no core.
//!
//! The thread claims each request by compare-and-swap, as the sentry does on its fallback
//! (`belljar_ring::claim`), so a request is answered once. It copies the bytes of a write from the
//! program's memory into the world's output, in order, and then gives the answer and `done`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use belljar_ring::{self as ring, Words};

use crate::batch::TouchedBatch;
use crate::layout::{self, PROGRAM, REGION_BASE, REGION_SIZE, STACK_END};
use crate::mac::remap_span;

/// How long the thread spins after its last request, before it parks (ADR 0017, the host's responder).
pub const SPIN: Duration = Duration::from_micros(5);

/// The ring's words in the region, at the host's address of `RING`.
#[derive(Clone, Copy)]
struct RingWords {
    base: *const u8,
}

// SAFETY: the words are atomics in the region, which outlives the thread (the responder is joined
// before the region is cleared or given back).
unsafe impl Send for RingWords {}

impl RingWords {
    fn word(&self, offset: u64) -> &AtomicU64 {
        // SAFETY: `offset` is a word of the ring (belljar_ring), inside the region, 8-byte aligned.
        unsafe { &*(self.base.add(offset as usize).cast::<AtomicU64>()) }
    }
}

impl Words for RingWords {
    fn load(&self, offset: u64) -> u64 {
        self.word(offset).load(Ordering::SeqCst)
    }
    fn store(&self, offset: u64, value: u64) {
        self.word(offset).store(value, Ordering::SeqCst)
    }
    fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64> {
        self.word(offset)
            .compare_exchange(expect, new, Ordering::SeqCst, Ordering::SeqCst)
    }
}

/// What the responder did, for measurements and tests.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Requests the thread answered.
    pub served: u64,
    /// Times the thread parked.
    pub parks: u64,
    /// The thread's own CPU time, in nanoseconds, from its start to its stop (ADR 0021's gate of
    /// 1% of a core is read from this).
    pub cpu_ns: u64,
}

#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

/// `CLOCK_THREAD_CPUTIME_ID` on macOS.
const CLOCK_THREAD_CPUTIME_ID: i32 = 16;

unsafe extern "C" {
    fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
}

/// The calling thread's CPU time, in nanoseconds.
fn thread_cpu_ns() -> u64 {
    let mut t = Timespec { sec: 0, nsec: 0 };
    // SAFETY: `t` is a valid timespec for the call; the clock is a constant of the platform.
    let code = unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut t) };
    if code != 0 {
        return 0;
    }
    t.sec as u64 * 1_000_000_000 + t.nsec as u64
}

/// The responder's shared state.
struct Shared {
    stop: AtomicBool,
    served: AtomicU64,
    parks: AtomicU64,
    cpu_ns: AtomicU64,
    /// The pages the ring's writes touched, remapped in batches (ADR 0022). Only the answers touch
    /// it, and `finish` flushes it, with the guest stopped.
    batch: Mutex<TouchedBatch>,
}

/// A running responder. Dropping it stops and joins the thread, so the region can be cleared after.
pub struct Responder {
    region: Guest,
    shared: Arc<Shared>,
    thread: Thread,
    handle: Option<JoinHandle<()>>,
    /// The last fallback write, for the wake rule: a fallback within `SPIN` of the previous one
    /// starts a burst, and wakes a parked thread.
    last_fallback: Option<Instant>,
}

impl Responder {
    /// Starts the thread for the guest memory `region`, whose output is `out`. `remap` says
    /// whether the bytes it copies are remapped after (ADR 0019).
    pub fn start(region: Guest, out: Arc<Mutex<Vec<u8>>>, remap: bool) -> Responder {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            served: AtomicU64::new(0),
            parks: AtomicU64::new(0),
            cpu_ns: AtomicU64::new(0),
            batch: Mutex::new(TouchedBatch::default()),
        });
        // The ring lies `RING - REGION_BASE` bytes into the sentry's block.
        let words = RingWords {
            base: (region.block as *const u8)
                .wrapping_add((belljar_ring::RING - REGION_BASE) as usize),
        };
        let s = shared.clone();
        let region_for_thread = region;
        let handle = thread::Builder::new()
            .name("belljar-ring".into())
            .spawn(move || serve(words, region_for_thread, &out, remap, &s))
            .expect("the ring's thread starts");
        let thread = handle.thread().clone();
        Responder {
            region,
            shared,
            thread,
            handle: Some(handle),
            last_fallback: None,
        }
    }

    /// Called when the sentry makes an ordinary write (the fallback): wakes the thread if this
    /// fallback starts a burst (ADR 0017, the host's responder).
    pub fn fallback(&mut self) {
        let now = Instant::now();
        if self
            .last_fallback
            .is_some_and(|last| now.duration_since(last) < SPIN)
        {
            self.thread.unpark();
        }
        self.last_fallback = Some(now);
    }

    /// What the thread did so far.
    pub fn stats(&self) -> Stats {
        Stats {
            served: self.shared.served.load(Ordering::SeqCst),
            parks: self.shared.parks.load(Ordering::SeqCst),
            cpu_ns: self.shared.cpu_ns.load(Ordering::SeqCst),
        }
    }
}

impl Responder {
    /// Stops the thread, waits for it, and gives what it did. The stats are final only after this.
    pub fn finish(mut self) -> Result<Stats, belljar::Error> {
        self.stop_and_join();
        // The guest is stopped now: the batch's last pages are remapped, as the vCPU's are.
        let remaining = self.shared.batch.lock().expect("the batch lock").take();
        let remapped = match remaining {
            Some(span) => remap_span(self.region.pool as *mut u8, self.region.pool_len, span),
            None => Ok(()),
        };
        remapped.map(|()| self.stats())
    }

    fn stop_and_join(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        self.thread.unpark();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for Responder {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// The guest's memory on the host (ADR 0029): the sentry's block, which holds the ring and the
/// tables, and the pool, which holds the program's bytes.
#[derive(Clone, Copy)]
pub struct Guest {
    /// The host's address of the sentry's block.
    pub block: usize,
    /// The host's address of the pool.
    pub pool: usize,
    /// The pool's length.
    pub pool_len: usize,
    /// The host's address of the image's mapping, or 0 (ADR 0074).
    pub image: usize,
    /// The image mapping's length.
    pub image_len: usize,
}

impl Guest {
    /// The memories a write's bytes are read from.
    fn memory(&self) -> layout::Guest<'_> {
        // SAFETY: the block, the pool and the image are mapped for the platform's life, and
        // outlive the responder; the image is read-only.
        unsafe {
            layout::Guest {
                block: std::slice::from_raw_parts(self.block as *const u8, REGION_SIZE as usize),
                pool: std::slice::from_raw_parts(self.pool as *const u8, self.pool_len),
                image: if self.image == 0 {
                    &[]
                } else {
                    std::slice::from_raw_parts(self.image as *const u8, self.image_len)
                },
            }
        }
    }
}

/// The thread's loop: serve what is claimed, spin for `SPIN`, then park until woken.
fn serve(words: RingWords, region: Guest, out: &Mutex<Vec<u8>>, remap: bool, shared: &Shared) {
    let start = thread_cpu_ns();
    serve_until_stopped(words, region, out, remap, shared);
    shared
        .cpu_ns
        .store(thread_cpu_ns().saturating_sub(start), Ordering::SeqCst);
}

fn serve_until_stopped(
    words: RingWords,
    region: Guest,
    out: &Mutex<Vec<u8>>,
    remap: bool,
    shared: &Shared,
) {
    let mut last = Instant::now();
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            return;
        }
        let seq = words.load(ring::SEQ);
        if words.load(ring::CLAIMED) < seq {
            if ring::claim(&words, seq) {
                answer(words, region, out, remap, seq, &shared.batch);
                shared.served.fetch_add(1, Ordering::SeqCst);
                last = Instant::now();
            }
            continue;
        }
        if last.elapsed() < SPIN {
            std::hint::spin_loop();
            continue;
        }
        // Parked: flag it first, then look once more, so a request written meanwhile is served
        // and not left to a sleeping thread.
        words.store(ring::PARKED, 1);
        shared.parks.fetch_add(1, Ordering::SeqCst);
        if words.load(ring::CLAIMED) < words.load(ring::SEQ) || shared.stop.load(Ordering::SeqCst) {
            words.store(ring::PARKED, 0);
            continue;
        }
        thread::park();
        words.store(ring::PARKED, 0);
        last = Instant::now();
    }
}

/// Answers the claimed request `seq`: a write is copied into `out`; anything else, or a write that
/// does not check, is answered with `EIO` and never a crash (ADR 0017, a failure is an answer).
fn answer(
    words: RingWords,
    region: Guest,
    out: &Mutex<Vec<u8>>,
    remap: bool,
    seq: u64,
    batch: &Mutex<TouchedBatch>,
) {
    let (nr, fd, buf, len) = ring::request(&words);
    let call = ring::write_call(nr, fd, buf, len, (PROGRAM.0, STACK_END)).ok();
    // The tables say where the bytes are, in the pool or the image (ADR 0029, ADR 0074); a buffer
    // not backed is refused.
    let memory = region.memory();
    let pieces = call.and_then(|c| {
        // The sentry puts on the ring only the writes of the first address space (ADR 0034).
        layout::pieces(&memory, layout::TABLES, c.buf, c.len, false)
    });
    let result = match (call, pieces) {
        (Some(call), Some(pieces)) => {
            let mut sink = out.lock().expect("the output lock");
            // The vCPU does not write the pieces while the request is claimed (the sentry waits
            // for `done`).
            for &piece in &pieces {
                sink.extend_from_slice(memory.bytes(piece));
            }
            drop(sink);
            // The pages are remapped before `done`, while the guest waits (ADR 0022). A failed
            // remap is not a silent charge: the write is answered as failed. The image is the
            // host's file, not memory the world charged (ADR 0074).
            let remapped = !remap || {
                let mut b = batch.lock().expect("the batch lock");
                pieces
                    .iter()
                    .filter(|p| p.source == layout::Source::Pool)
                    .all(|p| match b.touch(p.at, p.len, region.pool_len) {
                        Some(span) => {
                            remap_span(region.pool as *mut u8, region.pool_len, span).is_ok()
                        }
                        None => true,
                    })
            };
            if remapped { call.len as i64 } else { ring::EIO }
        }
        _ => ring::EIO,
    };
    words.store(ring::RESULT, result as u64);
    words.store(ring::DONE, seq);
}
