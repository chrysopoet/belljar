//! Sentry spinlock, deferred block zeroing, block pinning, guest clocks, cache maintenance,
//! ring transport, and host hypercall wrappers.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};

use poet_vm_linux::counts;
use poet_vm_linux::{MAX_THREADS, NewThread, Pool, Release, Sentry, errno};
use poet_vm_ring::{self as ring, Words};

use crate::guest_mem::GuestMemory;
use crate::layout::{BLOCK, CONTROL_MEMORY_OUT, PHYSMAP, POOL_BASE, compact_build, write_u64};

/// The pool, made in place (it is about 140 KiB, more than the sentry's stack).
struct PoolCell(UnsafeCell<Pool>);
// SAFETY: touched only under `LOCK`, as `Cell`.
unsafe impl Sync for PoolCell {}

static POOL: PoolCell = PoolCell(UnsafeCell::new(Pool::EMPTY));

pub(crate) fn pool() -> &'static mut Pool {
    // SAFETY: called under `LOCK`; no reference to the pool outlives the call that takes it.
    unsafe { &mut *POOL.0.get() }
}

/// The sentry's lock: held by the vCPU whose call or fault the sentry is answering. A
/// vCPU that finds it held spins, as every holder lets go within a call.
static LOCK: AtomicBool = AtomicBool::new(false);
/// The threads the world runs, stored before the lock is let go. While there is one, no other vCPU
/// runs and only the caller can start one, so the lock is not taken: a call costs what it did
/// before threads.
static THREADS_LIVE: AtomicU64 = AtomicU64::new(1);
/// The thread slots that may have a signal due, a bit each, which the sentry keeps: a
/// thread whose bit is clear learns that no signal is due without taking the lock.
pub(crate) static SIGNAL_SLOTS: AtomicU64 = AtomicU64::new(0);
/// Whether the world is deterministic: its clocks then count the run's own time (ADR h5d2).
pub(crate) static DETERMINISTIC: AtomicBool = AtomicBool::new(false);
/// A deterministic world's counter: a microsecond of ticks for each call, and the time each
/// sleep and each wait that timed out asked for. Its threads take turns, so the order of its
/// changes is the run's.
pub(crate) static RUN_TICKS: AtomicU64 = AtomicU64::new(0);
/// The ticks of a microsecond.
pub(crate) static TICKS_PER_US: AtomicU64 = AtomicU64::new(1);
/// The counter at the world's next timer, which the sentry keeps, or `u64::MAX`: a thread waits
/// no longer than this, then fires it (`alarm_rang`).
pub(crate) static ALARM_TICKS: AtomicU64 = AtomicU64::new(u64::MAX);

// Only the holder sets this diagnostic while dispatching a call.
#[cfg(feature = "counts")]
pub(crate) static DISPATCH: AtomicU64 = AtomicU64::new(u64::MAX);

/// How many `fork`s the world has made. Only a `fork` marks an entry shared again, so a
/// copy made after the lock whose entry reads as before, with no `fork` meanwhile, was not taken
/// over and written by another thread in between.
pub(crate) static FORKS: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Guard {
    acquired: u64,
    #[cfg(feature = "counts")]
    pub(crate) wait: u64,
}

/// A leaf in the instrumented build so the link register names the waiting call site.
#[cfg_attr(feature = "counts", inline(never))]
#[cfg_attr(not(feature = "counts"), inline(always))]
fn acquire() {
    while LOCK
        .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        while LOCK.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
    }
}

/// Takes the lock, or nothing when the caller is the world's only thread.
#[cfg_attr(feature = "counts", inline(always))]
pub(crate) fn lock() -> Option<Guard> {
    if THREADS_LIVE.load(Ordering::Acquire) <= 1 {
        return None;
    }
    let t0 = counts::now();
    acquire();
    let t1 = counts::now();
    counts::add(counts::LOCKS, 1);
    counts::add(counts::LOCK_WAIT_TICKS, t1.wrapping_sub(t0));
    deferred(slot()).holds = true;
    Some(Guard {
        acquired: t1,
        #[cfg(feature = "counts")]
        wait: t1.wrapping_sub(t0),
    })
}

/// Records how many threads the world runs, the last change to the state before the lock goes.
pub(crate) fn count_threads(sentry: &Sentry<'static, GuestMemory>) {
    THREADS_LIVE.store(sentry.threads() as u64, Ordering::Release);
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mine = deferred(slot());
        mine.holds = false;
        counts::add(
            counts::LOCK_HOLD_TICKS,
            counts::now().wrapping_sub(self.acquired),
        );
        LOCK.store(false, Ordering::Release);
        mine.run(true);
    }
}

/// The most zeroings a vCPU keeps for after the lock; a call that asks for more zeroes
/// the rest under the lock.
const DEFER_MAX: usize = 8;

/// The zeroings a call asked for, kept by the vCPU that answered it until it lets the lock go:
/// each is a pool block, pinned, and the range of it to zero. Only its own vCPU touches
/// it. Each is one word (`Zeroing`), so the 64 of them fit the sentry's block.
pub(crate) struct Deferred {
    /// Whether this vCPU holds the lock: only then is a zeroing kept for later.
    pub(crate) holds: bool,
    count: usize,
    items: [Zeroing; DEFER_MAX],
}

/// A zeroing kept for after the lock, in one word: the pool block (14 bits, below
/// `MAX_BLOCKS`), the offset in it (21 bits, below 2 MiB) and the length (22 bits, at most 2 MiB).
#[derive(Clone, Copy)]
struct Zeroing(u64);

const _: () = assert!(poet_vm_linux::pool::MAX_BLOCKS <= 1 << 14 && BLOCK == 1 << 21);

impl Zeroing {
    const NONE: Zeroing = Zeroing(0);

    fn new(block: u32, offset: u32, len: u32) -> Zeroing {
        Zeroing(u64::from(block) | u64::from(offset) << 14 | u64::from(len) << 35)
    }

    fn block(self) -> u32 {
        (self.0 & 0x3fff) as u32
    }

    fn offset(self) -> u32 {
        (self.0 >> 14 & 0x1f_ffff) as u32
    }

    fn len(self) -> u32 {
        (self.0 >> 35 & 0x3f_ffff) as u32
    }
}

impl Deferred {
    const EMPTY: Deferred = Deferred {
        holds: false,
        count: 0,
        items: [Zeroing::NONE; DEFER_MAX],
    };

    /// Keeps the zeroing of `len` bytes at `offset` of pool block `block` for after the lock, and
    /// pins the block; `false` when this vCPU does not hold the lock or keeps as many as it can.
    pub(crate) fn keep(&mut self, block: u32, offset: u32, len: u32) -> bool {
        if !self.holds || self.count == DEFER_MAX {
            return false;
        }
        PINS[block as usize].fetch_add(1, Ordering::Relaxed);
        self.items[self.count] = Zeroing::new(block, offset, len);
        self.count += 1;
        true
    }

    /// Zeroes what was kept, through the physmap, and lets each block go: after the lock is let
    /// go, before the call returns to the program, or under it (`outside` false) when the sentry
    /// is about to read or write the program's memory.
    pub(crate) fn run(&mut self, outside: bool) {
        for z in &self.items[..self.count] {
            let (block, offset, len) = (z.block(), z.offset(), z.len());
            let _t = counts::span(counts::RANGE_ZERO_TICKS);
            counts::add(counts::RANGE_ZERO_BYTES, u64::from(len));
            if outside {
                counts::add(counts::ZERO_OUTSIDE_BYTES, u64::from(len));
            }
            zero_blocks(
                PHYSMAP + u64::from(block) * BLOCK + u64::from(offset),
                len as usize,
            );
            // SAFETY: a barrier changes no data; the zeroes are seen before the pin goes.
            unsafe { asm!("dsb ish", options(nostack)) };
            PINS[block as usize].fetch_sub(1, Ordering::Release);
        }
        self.count = 0;
    }

    /// Drops what was kept for `block`, which this vCPU frees: a freed block is zeroed when it is
    /// taken again.
    fn forget(&mut self, block: u32) {
        let mut i = 0;
        while i < self.count {
            if self.items[i].block() == block {
                PINS[block as usize].fetch_sub(1, Ordering::Release);
                self.items[i] = self.items[self.count - 1];
                self.count -= 1;
            } else {
                i += 1;
            }
        }
    }
}

struct DeferredCell(UnsafeCell<[Deferred; MAX_THREADS]>);
// SAFETY: each vCPU touches only the entry of its own thread slot.
unsafe impl Sync for DeferredCell {}
static DEFERRED: DeferredCell = DeferredCell(UnsafeCell::new([Deferred::EMPTY; MAX_THREADS]));

/// The zeroings kept by the vCPU of thread slot `slot`.
pub(crate) fn deferred(slot: u32) -> &'static mut Deferred {
    // SAFETY: the entry of a slot is touched only by the vCPU that runs that slot's thread, and
    // never by two calls of it at once.
    unsafe { &mut (*DEFERRED.0.get())[slot as usize % MAX_THREADS] }
}

/// For each pool block, the zeroings kept for after the lock that name it. A block is
/// not freed, shared or copied while it has one.
pub(crate) static PINS: [AtomicU16; poet_vm_linux::pool::MAX_BLOCKS] =
    [const { AtomicU16::new(0) }; poet_vm_linux::pool::MAX_BLOCKS];

/// Waits until no zeroing kept by another vCPU names `block`, dropping this vCPU's own.
pub(crate) fn unpin(block: u32) {
    deferred(slot()).forget(block);
    while PINS[block as usize].load(Ordering::Acquire) != 0 {
        core::hint::spin_loop();
    }
}

/// Frees pool block `block` once no zeroing names it.
pub(crate) fn free_block(block: u32) {
    unpin(block);
    pool().free(block, ticks());
}

/// The slot of the thread this vCPU runs, which the host keeps in `TPIDR_EL1`.
pub(crate) fn slot() -> u32 {
    let v: u64;
    // SAFETY: reading TPIDR_EL1 has no effect.
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) v, options(nomem, nostack)) };
    v as u32
}

pub(crate) fn ticks() -> u64 {
    let v: u64;
    // SAFETY: reading the virtual counter has no effect.
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack)) };
    v
}

/// The counter the world's clocks read at a call: the guest's, or in a deterministic world the
/// run's own, which moves a microsecond each call.
pub(crate) fn clock_ticks() -> u64 {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        let step = TICKS_PER_US.load(Ordering::Relaxed);
        RUN_TICKS.fetch_add(step, Ordering::Relaxed) + step
    } else {
        ticks()
    }
}

/// The counter now, as the world's clocks read it, without moving a deterministic world's on.
pub(crate) fn now_ticks() -> u64 {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        RUN_TICKS.load(Ordering::Relaxed)
    } else {
        ticks()
    }
}

/// `ticks` of the counter in nanoseconds, rounded up.
pub(crate) fn ns_of(ticks: u64) -> u64 {
    (u128::from(ticks) * 1_000_000_000)
        .div_ceil(u128::from(frequency().max(1)))
        .min(u128::from(u64::MAX - 1)) as u64
}

/// In a deterministic world, moves its counter on by `ns` nanoseconds: a sleep or a wait's time
/// limit that ran out.
pub(crate) fn pass_time(ns: u64) {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        let t = (u128::from(ns) * u128::from(frequency()) / 1_000_000_000)
            .min(u128::from(u64::MAX / 2)) as u64;
        RUN_TICKS.fetch_add(t, Ordering::Relaxed);
    }
}

/// A futex wait on the host, which moves a deterministic world's counter on when its time limit
/// ran out. Gives the host's answer.
pub(crate) fn host_wait(addr: u64, value: u32, bitset: u32, timeout_ns: Option<u64>) -> u64 {
    let answer = host_thread_call(
        0,
        [
            addr,
            u64::from(value),
            u64::from(bitset),
            timeout_ns.unwrap_or(u64::MAX),
        ],
    );
    if let Some(ns) = timeout_ns.filter(|_| answer as i64 == -errno::ETIMEDOUT) {
        pass_time(ns);
    }
    answer
}

pub(crate) fn frequency() -> u64 {
    let v: u64;
    // SAFETY: reading the counter frequency has no effect.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nomem, nostack)) };
    v
}

/// Ends the run as out of memory when the pool has no block left, else as a fault.
pub(crate) fn fault_or_out_of_memory() -> ! {
    let pool = pool();
    if pool.count_used() >= pool.blocks() {
        write_u64(CONTROL_MEMORY_OUT, 1);
    }
    fault()
}

pub(crate) fn fault() -> ! {
    // SAFETY: `hvc` to the host, which ends the run.
    unsafe { asm!("hvc #2", options(noreturn)) }
}

/// Asks the host to start the thread `t` on a vCPU of its own: `hvc #5`, with its slot, stack
/// and thread pointer, and `space`, the `TTBR0_EL1` of a forked child (0: the caller's). The
/// frame to copy is at the slot's place. The host answers 0, or a negative errno.
pub(crate) fn start_thread(t: NewThread, space: u64) -> u64 {
    let answer: u64;
    // SAFETY: `hvc #5` is the host's thread start; it answers in x0.
    unsafe {
        asm!(
            "hvc #5",
            inout("x0") u64::from(t.slot) => answer,
            in("x1") t.stack,
            in("x2") t.tls.unwrap_or(0),
            in("x3") u64::from(t.tls.is_some()),
            in("x4") space,
            options(nostack),
        );
    }
    answer
}

/// The host's link call (ADR nz4h): `op` of `poet_vm_linux::link::op`, with five words. The host
/// answers at once, never waiting, except for `WAIT`.
pub(crate) fn host_link_call(op: u64, words: [u64; 5]) -> u64 {
    let answer: u64;
    // SAFETY: `hvc #7` is the host's link call; it answers in x0.
    unsafe {
        asm!(
            "hvc #7",
            inout("x0") op => answer,
            in("x1") words[0],
            in("x2") words[1],
            in("x3") words[2],
            in("x4") words[3],
            in("x5") words[4],
            options(nostack),
        );
    }
    answer
}

/// A call about this thread the host carries out, without the lock: `hvc #6`, with `kind` (0 a
/// futex wait, 1 a futex wake, 2 a sleep, 3 the thread's end) and its words.
pub(crate) fn host_thread_call(kind: u64, words: [u64; 4]) -> u64 {
    let answer: u64;
    // SAFETY: `hvc #6` is the host's thread call; it answers in x0.
    unsafe {
        asm!(
            "hvc #6",
            inout("x0") kind => answer,
            in("x1") words[0],
            in("x2") words[1],
            in("x3") words[2],
            in("x4") words[3],
            options(nostack),
        );
    }
    answer
}

/// Asks the host to spill data pages `first..first + count` of the layer: `hvc #4`.
/// The host answers 0 in x0 once they are in the file and recorded as spilled; anything else
/// ends the run.
pub(crate) fn spill(first: u32, count: u32) {
    let answer: u64;
    // SAFETY: `hvc #4` is the host's spill call; it returns its answer in x0.
    unsafe {
        asm!(
            "hvc #4",
            inout("x0") first as u64 => answer,
            inout("x1") count as u64 => _,
            options(nostack),
        );
    }
    if answer != 0 {
        fault();
    }
}

/// Return an unused block under the allocation lock. Only the host can
/// confirm that a fresh anonymous mapping replaced the original pages.
pub(crate) fn give_back(release: Release) {
    let replaced: u64;
    // SAFETY: hvc 3 accepts the physical address, length and replacement request.
    // The host returns 1 in x0 only after replacing and remapping the block.
    unsafe {
        asm!(
            "hvc #3",
            inout("x0") POOL_BASE + u64::from(release.block) * BLOCK => replaced,
            inout("x1") BLOCK => _,
            in("x2") u64::from(compact_build()),
            options(nostack),
        );
    }
    if replaced == 1 {
        pool().replaced(release.block);
    }
}

/// The ring's word at `offset` from `RING`, in the sentry's block.
fn ring_word(offset: u64) -> &'static AtomicU64 {
    // SAFETY: the ring is in the sentry's block, mapped for the sentry for the whole run; every
    // offset passed is a word of the ring (poet-vm-ring).
    unsafe { &*((ring::RING + offset) as *const AtomicU64) }
}

/// The ring's words, as the sentry reads and writes them: sequentially consistent atomics.
struct RingWords;

impl Words for RingWords {
    fn load(&self, offset: u64) -> u64 {
        ring_word(offset).load(Ordering::SeqCst)
    }
    fn store(&self, offset: u64, value: u64) {
        ring_word(offset).store(value, Ordering::SeqCst)
    }
    fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64> {
        ring_word(offset).compare_exchange(expect, new, Ordering::SeqCst, Ordering::SeqCst)
    }
}

/// Sends a write to the host through the ring. Gives the host's answer when the host
/// served it. Gives `None` when the sentry claimed the request itself, because the host was
/// parked: then the sentry makes the ordinary call, and the host does not serve this request.
pub(crate) fn ring_write(seq: &mut u64, fwd: [u64; 6]) -> Option<u64> {
    let words = RingWords;
    *seq += 1;
    let s = *seq;
    words.store(ring::NR, ring::WRITE);
    words.store(ring::A0, fwd[0]);
    words.store(ring::A1, fwd[1]);
    words.store(ring::A2, fwd[2]);
    // The sequence number last: the host reads the request once it sees `seq`.
    words.store(ring::SEQ, s);
    if words.load(ring::PARKED) != 0 && ring::claim(&words, s) {
        return None;
    }
    while words.load(ring::DONE) != s {
        core::hint::spin_loop();
    }
    Some(words.load(ring::RESULT))
}

/// Cleans the data cache to the point of unification over the range, then invalidates every
/// instruction cache, as `CTR_EL0` says each is needed (IDC, bit 28; DIC, bit 29). A block of the
/// pool used again may hold another program's code in the instruction cache.
pub(crate) fn sync_code_range(addr: u64, len: usize) {
    let ctr: u64;
    // SAFETY: reading CTR_EL0 has no effect.
    unsafe { asm!("mrs {}, ctr_el0", out(reg) ctr, options(nomem, nostack)) };
    if ctr & (1 << 28) == 0 {
        let line = 4u64 << ((ctr >> 16) & 0xf);
        let mut at = addr / line * line;
        while at < addr + len as u64 {
            // SAFETY: a cache clean of memory the caller just wrote.
            unsafe { asm!("dc cvau, {}", in(reg) at, options(nostack)) };
            at += line;
        }
    }
    // SAFETY: barriers and an invalidation of the instruction caches change no data.
    unsafe {
        asm!("dsb ish", options(nostack));
        if ctr & (1 << 29) == 0 {
            asm!("ic ialluis", "dsb ish", options(nostack));
        }
        asm!("isb", options(nostack));
    }
}

/// Zeroes `len` bytes at `addr`, a multiple of the cache block with `dc zva`, which clears a whole
/// block per instruction. The block size is read from DCZID_EL0. Any other range is
/// written byte by byte. The range lies in the program's memory or in the physmap, checked by the
/// caller.
pub(crate) fn zero_blocks(addr: u64, len: usize) {
    let dczid: u64;
    // SAFETY: reading DCZID_EL0 has no effect.
    unsafe { asm!("mrs {}, dczid_el0", out(reg) dczid, options(nomem, nostack)) };
    // Bit 4 set: `dc zva` is prohibited; then only the bytes are written.
    let block = if dczid & (1 << 4) == 0 {
        4usize << (dczid & 0xf)
    } else {
        0
    };
    let aligned = block != 0 && addr % block as u64 == 0 && len % block == 0;
    if !aligned {
        // SAFETY: the caller checked that the range lies in the program's memory.
        unsafe { core::ptr::write_bytes(addr as *mut u8, 0, len) };
        return;
    }
    let mut at = addr;
    let end = addr + len as u64;
    while at < end {
        // SAFETY: the block lies in the program's memory, which the caller checked.
        unsafe { asm!("dc zva, {}", in(reg) at, options(nostack)) };
        at += block as u64;
    }
}
