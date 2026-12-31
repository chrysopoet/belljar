//! poet-vm's sentry: the guest's kernel privilege. The vectors (`vectors.S`) call in here for each
//! system call the program makes, and `poet-vm-linux` answers the file calls from the image.
//!
//! The host writes the control block before the run and reads the result block after it. Each of
//! the program's threads runs on a vCPU of its own, so the sentry's state is a single
//! static behind a lock that every call and every fault takes. A call that waits (a futex, a
//! sleep) or starts a thread lets go of the lock first, and the host carries it out.
//!
//! The program's memory is backed on first touch: the sentry hands a block of the pool
//! to each 2 MiB block of the program's address space the first time the program or the sentry
//! touches it, and takes it back when nothing maps it. The addresses below are those of the host's
//! `poet-vm-hvf/src/layout.rs`: a change there is a change here.

#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};

use poet_vm_linux::{errno, nr, Clock, Delivery, ExecStart, Heap, LayerZone, Memory, NewThread, Pool, Processes, Ram, Regs, Release, Sentry, Step, ThreadExit, INOTIFY_AREA, MAX_PROCS, MAX_THREADS, PIPES, PIPES_PER_BLOCK, PIPE_SIZE, WAIT_WORDS};
use poet_vm_linux::counts;
use poet_vm_linux::heap::prot;
use poet_vm_linux::pool::Origin;
use poet_vm_ring::{self as ring, Words};
use poet_vm_image::{Image, ReadSet, DEFAULT_MISSES, MAX_SHARED};

global_asm!(include_str!("vectors.S"));
// The sentry's own memcpy, 64 bytes a step.
global_asm!(include_str!("memcpy.S"));

/// The program's loaded segments and its break.
const PROGRAM: (u64, u64) = (0x4020_0000, 0x8000_0000);
/// Where a program linked low goes, below the sentry's block: from 64 KiB, so a program linked at
/// 0x10000 starts, while the pages below stay unmapped and a null pointer faults.
const PROGRAM_LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
/// The sentry's own memory in the program's tables, which only EL1 reaches and every space shares:
/// the threads' stacks, a block a slot, and the pipes' block after them.
const SENTRY_AREA: u64 = 0x72_0000_0000;
/// The top of the program's stack, and of its address space.
const STACK_END: u64 = 0x70_0000_0000;
/// The bottom of the stack: 8 MiB, as `prlimit64` reports.
const STACK_START: u64 = STACK_END - (8 << 20);
/// The window of the program's mappings, above the image's range.
const WINDOW: (u64, u64) = (LAYER_BASE + LAYER_MAX, STACK_START - BLOCK);
/// A block of the program's address space and of the pool.
const BLOCK: u64 = 2 << 20;
/// Where the pool starts, in the guest's physical addresses.
const POOL_BASE: u64 = 0x8_0000_0000;
/// The page tables: level 1 first, then level 2 tables, each 4 KiB, from after the wait words to
/// the sentry's stack.
const TABLES: u64 = 0x4010_8000;
const TABLES_END: u64 = 0x401F_0000;
/// The dirty set the host reads after the world: one bit for each pool block handed out.
const DIRTY: u64 = 0x4010_1000;
/// The sparse set, after the dirty set: the pool blocks backed for the sentry's own memory, which
/// the host's clear zeroes only where a page holds bytes.
const SPARSE: u64 = DIRTY + poet_vm_linux::pool::MAX_BLOCKS as u64 / 8;
const _: () = assert!(SPARSE + poet_vm_linux::pool::MAX_BLOCKS as u64 / 8 <= CLONE_FRAMES);
/// Where the host maps the image, read-only.
const IMAGE_BASE: u64 = 0x1_0000_0000;
/// The most the image takes: 16 level 1 entries.
const IMAGE_MAX: u64 = 16 << 30;
/// Where the host maps a world's layer and the descriptors' paths, for EL1 only: from the image's
/// end.
const LAYER_BASE: u64 = IMAGE_BASE + IMAGE_MAX;
/// The most the layer and the paths take: 8 level 1 entries.
const LAYER_MAX: u64 = 8 << 30;
/// Where the frame of a thread's `clone` is copied for the host, 256 bytes a slot.
const CLONE_FRAMES: u64 = 0x4010_2000;
/// The frame: x0 to x30, 8 bytes each, and a word of padding.
const FRAME_WORDS: usize = 32;
/// The wait words, a word each, which the host reads for a wait: the pipes' change counters (ADR
/// 0033), the processes', the lock word and the poll word.
const WAIT_WORDS_AT: u64 = 0x4010_6000;
/// The initial ELF segments table the host writes before the run: count (`u64`), then up to 32
/// tuples of `(vaddr, memsz, prot)`.
const SEGMENTS_TABLE: u64 = 0x4010_7000;
const MAX_INITIAL_SEGMENTS: usize = 32;
/// The pipes' buffers: pool blocks only EL1 reaches, after the threads' stacks, each backed at
/// the first pipe of it.
const PIPES_VA: u64 = SENTRY_AREA + 64 * BLOCK;
/// The records of the address spaces (`Memory::space_records`): a block only EL1 reaches, after
/// the pipes' blocks, backed when a process first needs a space of its own.
const RECORDS_VA: u64 = PIPES_VA + PIPES.div_ceil(PIPES_PER_BLOCK) as u64 * BLOCK;
const _: () = assert!(MAX_PROCS * core::mem::size_of::<Heap>() <= BLOCK as usize);
/// inotify's watches and queues (`Memory::watch_area`): a block only EL1 reaches, after the
/// records, backed at the first `inotify_init1`.
const WATCHES_VA: u64 = RECORDS_VA + BLOCK;
const _: () = assert!(INOTIFY_AREA <= BLOCK as usize);
/// The table of the world's processes: a block only EL1 reaches, after
/// inotify's, backed when the sentry starts. A block the world has not used is zeroes, which is
/// `Processes::NEW`, and making the sentry writes PID 1's entry alone.
const PROCESSES_VA: u64 = WATCHES_VA + BLOCK;
const _: () = assert!(core::mem::size_of::<Processes>() <= BLOCK as usize);
/// Read-only, EL0-executable `rt_sigreturn` trampoline page in the shared `SENTRY_AREA` level 1
/// entry so signal handlers return cleanly while guest stacks remain non-executable (NX).
const SIGRETURN_VA: u64 = PROCESSES_VA + BLOCK;
const _: () = assert!(SIGRETURN_VA + BLOCK <= SENTRY_AREA + (1 << 30), "in the area's level 1 entry");

#[repr(C, align(4096))]
struct SigreturnPage {
    code: [u32; 2],
    _pad: [u32; 1022],
}

/// `mov x8, #139; svc #0` (`rt_sigreturn`), padded with zeroes to one 4 KiB page.
static SIGRETURN_PAGE: SigreturnPage = SigreturnPage {
    code: [0xd280_1168, 0xd400_0001],
    _pad: [0; 1022],
};

#[repr(C, align(4096))]
struct SigreturnTable(UnsafeCell<[u64; 512]>);
// SAFETY: written once during single-threaded `sentry_start` before EL0 runs.
unsafe impl Sync for SigreturnTable {}

static SIGRETURN_L3: SigreturnTable = SigreturnTable(UnsafeCell::new([0; 512]));
const _: () = assert!(
    WAIT_WORDS_AT + 4 * WAIT_WORDS as u64 <= SEGMENTS_TABLE
        && SEGMENTS_TABLE + 0x1000 <= TABLES
        && TABLES < TABLES_END
);
/// The CPUs the host has, for `sched_getaffinity`.
const CONTROL_CPUS: u64 = CONTROL + 120;
/// `AT_HWCAP` and `AT_HWCAP2`, which the host works out from the vCPU's ID registers.
const CONTROL_CAPS: u64 = CONTROL + 128;
/// The control block the host writes: a magic, the image's address and its length.
const CONTROL: u64 = 0x4010_0000;
/// The result block the sentry writes at the end: the magic, the ticks and the read set.
const RESULT: u64 = 0x4010_0100;
/// The paths that take no write, as `poet_vm_linux::read_only` writes them (ADR rncn).
const READ_ONLY: u64 = 0x4010_0800;
const MAGIC_CONTROL: u64 = 0x424a_4354_524c_0001;
/// The host's wall clock at the run's start, in nanoseconds since the Unix epoch.
const CONTROL_EPOCH: u64 = CONTROL + 56;
/// 1 when the world is deterministic (ADR h5d2), then the memory it is told of, in bytes.
const CONTROL_DETERMINISTIC: u64 = CONTROL + 144;
const CONTROL_RAM: u64 = CONTROL + 152;
/// 1 when the world has a boundary port of its caller's, so a `socket` makes a link (ADR nz4h).
const CONTROL_BOUNDARY: u64 = CONTROL + 168;
/// The standard streams the caller gave as links, a bit each, in the next byte those that are
/// sockets (ADR hf8d), and in the third those that are terminals (ADR hku3).
const CONTROL_STREAMS: u64 = CONTROL + 176;
/// The first program's working folder: its path's address and length, or zeroes (ADR hf8d).
const CONTROL_DIR: u64 = CONTROL + 184;
/// The signals the caller sends from outside the world, a bit each, which the host sets and the
/// sentry takes (ADR hku3).
const CONTROL_OUTSIDE: u64 = CONTROL + 200;
/// 1 once the world needed a block of memory and its pool had none left (ADR 2qux): the host
/// ends the run as out of memory.
const CONTROL_MEMORY_OUT: u64 = CONTROL + 208;
/// The image's own length, where its base starts in the image's range, and the base's length:
/// zeroes but the first for an image with no base (ADR kpw8).
const CONTROL_BASE: u64 = CONTROL + 216;
/// The number of the image's shared images; their places are at `SHARED_TABLE` (ADR kpw8).
const CONTROL_SHARED: u64 = CONTROL + 240;
// Final control word, set only on new compact build layers.
const CONTROL_COMPACT: u64 = CONTROL + 248;
/// Where each shared image lies in the image's range and its length, two words each.
const SHARED_TABLE: u64 = 0x4010_0600;

/// The word of signals from outside, in the control block.
fn outside_word() -> &'static AtomicU64 {
    // SAFETY: the control block is mapped for the sentry's whole life, the word is aligned, and the
    // host and the sentry touch it only atomically.
    unsafe { &*(CONTROL_OUTSIDE as *const AtomicU64) }
}
/// The list of paths that take no write, which the host wrote before the run.
fn read_only_list() -> &'static [u8] {
    // SAFETY: the area is in the sentry's block, mapped for the sentry's whole life, which only
    // the host writes, and only before the run.
    unsafe { core::slice::from_raw_parts(READ_ONLY as *const u8, poet_vm_linux::read_only::MAX) }
}
const MAGIC_RESULT: u64 = 0x424a_5245_5355_4c54;
/// Bits for the read set: one for each entry of an image of up to 2^20 entries.
const BITS_WORDS: usize = 1 << 14;

static BITS: [AtomicU64; BITS_WORDS] = [const { AtomicU64::new(0) }; BITS_WORDS];
static MISSES: [AtomicU64; DEFAULT_MISSES] = [const { AtomicU64::new(0) }; DEFAULT_MISSES];

const TABLE_DESC: u64 = 0b11;
const BLOCK_DESC: u64 = 0b01;
const AF: u64 = 1 << 10;
const SH_INNER: u64 = 0b11 << 8;
const AP_EL0: u64 = 1 << 6;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
/// The attributes of a block of the program's memory (non-executable by default), and of a
/// thread's sentry stack, which only the sentry reaches.
const PROGRAM_ATTRS: u64 = BLOCK_DESC | AF | SH_INNER | AP_EL0 | PXN | UXN | NG;
/// Not global: the TLB keeps the entry for its address space's ASID alone.
const NG: u64 = 1 << 11;
/// Where the pool is mapped for EL1 in every address space, with level 1 blocks.
const PHYSMAP: u64 = 0x78_0000_0000;
/// The level 1 index of the physmap's first GiB.
const PHYSMAP_L1: u64 = PHYSMAP >> 30;
/// The ASID's place in `TTBR0_EL1`.
const ASID_SHIFT: u64 = 48;
const STACK_ATTRS: u64 = BLOCK_DESC | AF | SH_INNER | PXN | UXN;
/// Read-only for EL0 and EL1 both (AP[2]).
const AP_RO: u64 = 1 << 7;
/// A software bit: the block is shared by a `fork` and copied when written.
const COW: u64 = 1 << 55;
const ADDRESS: u64 = 0x0000_ffff_ffff_f000;
/// A page of a level 3 table: its descriptor's low bits, as a table's at level 2.
const PAGE_DESC: u64 = 0b11;
/// A page of the guest, the granule of a level 3 table.
const PAGE: u64 = 0x1000;
/// The attributes of a page of the program's memory in a level 3 table (non-executable by default).
const PAGE_ATTRS: u64 = PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | UXN | NG;
/// A software bit: the page is the image's, read-only, and copied when written.
const FILE: u64 = 1 << 56;
/// A software bit: the page or block is intentionally read-only (`PROT_READ` / `.rodata` / `.text`).
const PROT_RO: u64 = 1 << 57;
/// The attributes of a page that names the image's.
const FILE_ATTRS: u64 = PAGE_ATTRS | AP_RO | FILE;
/// A software mark on an invalid page/block entry: a null guard below `PROGRAM_LOW` or `PROT_NONE`.
const GUARD: u64 = 1 << 58;
/// A software mark on an invalid page/block entry carrying explicit protection bits before backing.
const PROT_HINT: u64 = 1 << 59;
/// The pages at the address space's start that stay unmapped, in the first block's level 3 table.
const GUARD_PAGES: u64 = PROGRAM_LOW.0 / PAGE;

fn prot_extra(prot_bits: u64) -> u64 {
    let mut extra = 0u64;
    if prot_bits & prot::WRITE == 0 {
        extra |= AP_RO | PROT_RO;
    }
    if prot_bits & prot::EXEC == 0 {
        extra |= UXN;
    }
    extra
}

fn block_attrs(prot_bits: u64) -> u64 {
    (BLOCK_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | prot_extra(prot_bits)
}

fn page_attrs(prot_bits: u64) -> u64 {
    (PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | prot_extra(prot_bits)
}
/// The most pool blocks a world cuts into level 3 tables: 32,768 tables.
const L3_BLOCKS: usize = 64;
/// The tables of a block.
const L3_PER_BLOCK: usize = (BLOCK / PAGE) as usize;

/// The pool, made in place (it is about 140 KiB, more than the sentry's stack).
struct PoolCell(UnsafeCell<Pool>);
// SAFETY: touched only under `LOCK`, as `Cell`.
unsafe impl Sync for PoolCell {}

/// The sentry's lock: held by the vCPU whose call or fault the sentry is answering. A
/// vCPU that finds it held spins, as every holder lets go within a call.
static LOCK: AtomicBool = AtomicBool::new(false);
/// The threads the world runs, stored before the lock is let go. While there is one, no other vCPU
/// runs and only the caller can start one, so the lock is not taken: a call costs what it did
/// before threads.
static THREADS_LIVE: AtomicU64 = AtomicU64::new(1);
/// The thread slots that may have a signal due, a bit each, which the sentry keeps: a
/// thread whose bit is clear learns that no signal is due without taking the lock.
static SIGNAL_SLOTS: AtomicU64 = AtomicU64::new(0);
/// Whether the world is deterministic: its clocks then count the run's own time (ADR h5d2).
static DETERMINISTIC: AtomicBool = AtomicBool::new(false);
/// A deterministic world's counter: a microsecond of ticks for each call, and the time each
/// sleep and each wait that timed out asked for. Its threads take turns, so the order of its
/// changes is the run's.
static RUN_TICKS: AtomicU64 = AtomicU64::new(0);
/// The ticks of a microsecond.
static TICKS_PER_US: AtomicU64 = AtomicU64::new(1);
/// The counter at the world's next timer, which the sentry keeps, or `u64::MAX`: a thread waits
/// no longer than this, then fires it (`alarm_rang`).
static ALARM_TICKS: AtomicU64 = AtomicU64::new(u64::MAX);

struct Guard {
    acquired: u64,
    #[cfg(feature = "counts")]
    wait: u64,
}

/// A leaf in the instrumented build so the link register names the waiting call site.
#[cfg_attr(feature = "counts", inline(never))]
#[cfg_attr(not(feature = "counts"), inline(always))]
fn acquire() {
    while LOCK.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        while LOCK.load(Ordering::Relaxed) {
            core::hint::spin_loop();
        }
    }
}

/// Takes the lock, or nothing when the caller is the world's only thread.
#[cfg_attr(feature = "counts", inline(always))]
fn lock() -> Option<Guard> {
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
fn count_threads(sentry: &Sentry<'static, GuestMemory>) {
    THREADS_LIVE.store(sentry.threads() as u64, Ordering::Release);
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mine = deferred(slot());
        mine.holds = false;
        counts::add(counts::LOCK_HOLD_TICKS, counts::now().wrapping_sub(self.acquired));
        LOCK.store(false, Ordering::Release);
        mine.run(true);
    }
}

/// The most zeroings a vCPU keeps for after the lock; a call that asks for more zeroes
/// the rest under the lock.
const DEFER_MAX: usize = 8;

/// The zeroings a call asked for, kept by the vCPU that answered it until it lets the lock go
///: each is a pool block, pinned, and the range of it to zero. Only its own vCPU touches
/// it. Each is one word (`Zeroing`), so the 64 of them fit the sentry's block.
struct Deferred {
    /// Whether this vCPU holds the lock: only then is a zeroing kept for later.
    holds: bool,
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
    const EMPTY: Deferred = Deferred { holds: false, count: 0, items: [Zeroing::NONE; DEFER_MAX] };

    /// Keeps the zeroing of `len` bytes at `offset` of pool block `block` for after the lock, and
    /// pins the block; `false` when this vCPU does not hold the lock or keeps as many as it can.
    fn keep(&mut self, block: u32, offset: u32, len: u32) -> bool {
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
    fn run(&mut self, outside: bool) {
        for z in &self.items[..self.count] {
            let (block, offset, len) = (z.block(), z.offset(), z.len());
            let _t = counts::span(counts::RANGE_ZERO_TICKS);
            counts::add(counts::RANGE_ZERO_BYTES, u64::from(len));
            if outside {
                counts::add(counts::ZERO_OUTSIDE_BYTES, u64::from(len));
            }
            zero_blocks(PHYSMAP + u64::from(block) * BLOCK + u64::from(offset), len as usize);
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
fn deferred(slot: u32) -> &'static mut Deferred {
    // SAFETY: the entry of a slot is touched only by the vCPU that runs that slot's thread, and
    // never by two calls of it at once.
    unsafe { &mut (*DEFERRED.0.get())[slot as usize % MAX_THREADS] }
}

/// For each pool block, the zeroings kept for after the lock that name it. A block is
/// not freed, shared or copied while it has one.
static PINS: [AtomicU16; poet_vm_linux::pool::MAX_BLOCKS] = [const { AtomicU16::new(0) }; poet_vm_linux::pool::MAX_BLOCKS];

/// Waits until no zeroing kept by another vCPU names `block`, dropping this vCPU's own.
fn unpin(block: u32) {
    deferred(slot()).forget(block);
    while PINS[block as usize].load(Ordering::Acquire) != 0 {
        core::hint::spin_loop();
    }
}

/// Frees pool block `block` once no zeroing names it.
fn free_block(block: u32) {
    unpin(block);
    pool().free(block, ticks());
}

/// How many `fork`s the world has made. Only a `fork` marks an entry shared again, so a
/// copy made after the lock whose entry reads as before, with no `fork` meanwhile, was not taken
/// over and written by another thread in between.
static FORKS: AtomicU64 = AtomicU64::new(0);

/// The slot of the thread this vCPU runs, which the host keeps in `TPIDR_EL1`.
fn slot() -> u32 {
    let v: u64;
    // SAFETY: reading TPIDR_EL1 has no effect.
    unsafe { asm!("mrs {}, tpidr_el1", out(reg) v, options(nomem, nostack)) };
    v as u32
}
static POOL: PoolCell = PoolCell(UnsafeCell::new(Pool::EMPTY));
/// The tables written so far: the host's, then the sentry's.
static TABLES_USED: AtomicU64 = AtomicU64::new(0);
/// The block last found backed, plus one (0: none): most calls touch the block the last one did,
/// so this spares them the walk of the tables. `unback` forgets it, and so does a call from
/// another address space (`LAST_SPACE`).
static LAST_BACKED: AtomicU64 = AtomicU64::new(0);
/// The `TTBR0_EL1` of the last call: `LAST_BACKED` is of its space, and `entry` walks its level 1
/// table.
static LAST_SPACE: AtomicU64 = AtomicU64::new(TABLES);
/// Whether a second address space was ever made: until then every call runs the first, and the
/// block remembered as backed needs no check of the space.
static SPACES_MADE: AtomicBool = AtomicBool::new(false);
/// Whether a `fork` ever shared a block: until then no block is read-only, and a write by the
/// sentry needs no check.
static COW_LIVE: AtomicBool = AtomicBool::new(false);
/// Whether any read-only (`PROT_RO`) page or block has been installed.
static RO_LIVE: AtomicBool = AtomicBool::new(false);
/// The tables given back, a bit each from `TABLES`, taken before new ones.
static TABLES_FREE: [AtomicU64; TABLES_WORDS] = [const { AtomicU64::new(0) }; TABLES_WORDS];
const TABLES_WORDS: usize = ((TABLES_END - TABLES) / 0x1000).div_ceil(64) as usize;
/// The pool blocks cut into level 3 tables, each its index plus one, or 0.
static L3_BLOCK: [AtomicU64; L3_BLOCKS] = [const { AtomicU64::new(0) }; L3_BLOCKS];
/// The level 3 tables free, a bit each, by block of `L3_BLOCK` and table in it.
static L3_FREE: [AtomicU64; L3_BLOCKS * L3_PER_BLOCK / 64] = [const { AtomicU64::new(0) }; L3_BLOCKS * L3_PER_BLOCK / 64];
/// Whether a slot was ever a level 3 table: until then no path looks for one, so a world that maps
/// no file away from the image pays nothing for them.
static L3_LIVE: AtomicBool = AtomicBool::new(false);

/// The calling vCPU's `TTBR0_EL1`: its address space's level 1 table, and its ASID.
fn ttbr0() -> u64 {
    let v: u64;
    // SAFETY: reading TTBR0_EL1 has no effect.
    unsafe { asm!("mrs {}, ttbr0_el1", out(reg) v, options(nomem, nostack)) };
    v
}

/// The calling vCPU's `TTBR0_EL1`, after forgetting the block remembered as backed when it is of
/// another space. Called under the lock.
fn note_space() -> u64 {
    if !SPACES_MADE.load(Ordering::Relaxed) {
        return TABLES;
    }
    let space = ttbr0();
    if LAST_SPACE.load(Ordering::Relaxed) != space {
        LAST_BACKED.store(0, Ordering::Relaxed);
        LAST_SPACE.store(space, Ordering::Relaxed);
    }
    space
}

/// Whether the level 1 entry `i` is one every address space shares: the threads' stacks and the
/// pipes, the image (4 to 19), the layer (20 to 27) and the physmap. Those are found from the
/// first space's table, so a table made for one is made for all.
fn shared_l1(i: u64) -> bool {
    i == SENTRY_AREA >> 30
        || (IMAGE_BASE >> 30..(LAYER_BASE + LAYER_MAX) >> 30).contains(&i)
        || i >= PHYSMAP_L1
}

/// A zeroed table from the tables' range: one given back, or the next unused.
fn take_table() -> Option<u64> {
    let at = match TABLES_FREE.iter().enumerate().find(|(_, w)| w.load(Ordering::Relaxed) != 0) {
        Some((w, word)) => {
            let bits = word.load(Ordering::Relaxed);
            let i = u64::from(bits.trailing_zeros());
            word.store(bits & !(1 << i), Ordering::Relaxed);
            TABLES + (w as u64 * 64 + i) * 0x1000
        }
        None => {
            let used = TABLES_USED.load(Ordering::Relaxed);
            let at = TABLES + used * 0x1000;
            if at >= TABLES_END {
                return None;
            }
            TABLES_USED.store(used + 1, Ordering::Relaxed);
            at
        }
    };
    // SAFETY: the table lies in the tables' range of the sentry's block, and no entry names it.
    unsafe { core::ptr::write_bytes(at as *mut u8, 0, 0x1000) };
    Some(at)
}

/// Gives the table at `at` back.
fn free_table(at: u64) {
    let i = (at - TABLES) / 0x1000;
    let word = &TABLES_FREE[(i / 64) as usize];
    word.store(word.load(Ordering::Relaxed) | 1 << (i % 64), Ordering::Relaxed);
}

fn read_entry(at: u64) -> u64 {
    // SAFETY: callers pass an entry of a table in the sentry's block.
    unsafe { core::ptr::read_volatile(at as *const u64) }
}

fn write_entry(at: u64, value: u64) {
    // SAFETY: callers pass an entry of a table in the sentry's block.
    unsafe { core::ptr::write_volatile(at as *mut u64, value) }
}

/// Removes every TLB entry of `asid`, on every vCPU.
fn forget_asid(asid: u64) {
    // SAFETY: barriers and a TLB invalidation change no data.
    unsafe { asm!("dsb ishst", "tlbi aside1is, {}", "dsb ish", "isb", in(reg) asid << ASID_SHIFT, options(nostack)) };
}

fn pool() -> &'static mut Pool {
    // SAFETY: called under `LOCK`; no reference to the pool outlives the call that takes it.
    unsafe { &mut *POOL.0.get() }
}

/// Whether `[addr, addr + len)` lies in the program's memory: its segments and break, its
/// mappings, or its stack.
fn in_program(addr: u64, len: u64) -> bool {
    let Some(end) = addr.checked_add(len) else {
        return false;
    };
    (addr >= PROGRAM.0 && end <= PROGRAM.1)
        || (addr >= WINDOW.0 && end <= STACK_END)
        || (addr >= PROGRAM_LOW.0 && end <= PROGRAM_LOW.1)
}

/// The level 2 entry of `va`, with its table made when `make` is set and it has none.
/// The level 1 table is the calling vCPU's space's, as `note_space` found it, or the first
/// space's for an entry they share.
fn entry(va: u64, make: bool) -> Option<*mut u64> {
    let i = va >> 30;
    let base = if shared_l1(i) { TABLES } else { LAST_SPACE.load(Ordering::Relaxed) & ADDRESS };
    let l1 = (base + i * 8) as *mut u64;
    // SAFETY: the level 1 table is in the sentry's block; `va` is below 2^39, so the index is too.
    let mut desc = unsafe { core::ptr::read_volatile(l1) };
    if desc & 0b11 != TABLE_DESC {
        if !make {
            return None;
        }
        let at = take_table()?;
        desc = at | TABLE_DESC;
        // SAFETY: the table is zero before the walker can see it.
        unsafe {
            asm!("dsb ishst", options(nostack));
            core::ptr::write_volatile(l1, desc);
        }
    }
    Some(((desc & ADDRESS) + ((va >> 21) & 511) * 8) as *mut u64)
}

/// Whether the block of `va` is backed.
fn backed(va: u64) -> bool {
    if LAST_BACKED.load(Ordering::Relaxed) == va / BLOCK * BLOCK + 1 {
        return true;
    }
    // SAFETY: the entry lies in a table of the sentry's block.
    entry(va, false).is_some_and(|e| unsafe { core::ptr::read_volatile(e) } & 0b11 == BLOCK_DESC)
}

/// Backs the block of `va` with a block of the pool, for the program, zeroed if it was used before.
/// `None` when the pool or the tables are full.
fn back(va: u64) -> Option<()> {
    back_as(va, PROGRAM_ATTRS)
}

/// Backs the block of `va` with `attrs`.
fn back_as(va: u64, attrs: u64) -> Option<()> {
    let block_va = va / BLOCK * BLOCK;
    if LAST_BACKED.load(Ordering::Relaxed) == block_va + 1 {
        return Some(());
    }
    let e = entry(va, true)?;
    // SAFETY: the entry lies in a table of the sentry's block.
    let mut desc = unsafe { core::ptr::read_volatile(e) };
    if desc & 0b11 == BLOCK_DESC {
        LAST_BACKED.store(block_va + 1, Ordering::Relaxed);
        return Some(());
    }
    if desc & 0b11 == 0 && desc & GUARD != 0 {
        return None;
    }
    if block_va == 0 && desc & 0b11 != TABLE_DESC {
        // The first block is always a slot, so its guard pages stay unmapped.
        guard_first_block(e as u64)?;
        desc = read_entry(e as u64);
    }
    if desc & 0b11 == TABLE_DESC {
        let l3 = physmap_of(desc & ADDRESS);
        let page = read_entry(page_entry(l3, va));
        if page & GUARD != 0 {
            return None;
        }
        if page & 0b11 != PAGE_DESC {
            fill_slot(l3)?;
        }
        return Some(());
    }
    let eff_attrs = if attrs == PROGRAM_ATTRS && desc & PROT_HINT != 0 {
        if desc & PROT_RO != 0 {
            RO_LIVE.store(true, Ordering::Relaxed);
        }
        (BLOCK_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | (desc & (AP_RO | PROT_RO | UXN))
    } else {
        attrs
    };
    let taken = pool().take()?;
    let block = u64::from(taken.block);
    mark_dirty(block);
    if eff_attrs == STACK_ATTRS {
        mark_sparse(block);
    }
    // A block used before is zeroed through the physmap before the entry names it: once it does,
    // another thread of the space writes the block without a fault, and a zeroing after would
    // wipe what it wrote.
    if taken.zero {
        zero_block(block, false);
    }
    name_block(e, block, eff_attrs, block_va);
    Some(())
}

/// Zeroes pool block `block` through the physmap, counted; `outside` when the lock is not held.
fn zero_block(block: u64, outside: bool) {
    let t0 = counts::now();
    zero_blocks(PHYSMAP + block * BLOCK, BLOCK as usize);
    counts::add(counts::BLOCKS_ZEROED, 1);
    counts::add(counts::ZERO_TICKS, counts::now().wrapping_sub(t0));
    if outside {
        counts::add(counts::ZERO_OUTSIDE_BYTES, BLOCK);
    }
}

/// Writes the entry `e` of the slot at `block_va` to name pool block `block`, zeroed or fresh.
fn name_block(e: *mut u64, block: u64, attrs: u64, block_va: u64) {
    counts::add(counts::BLOCKS_BACKED, 1);
    // SAFETY: the entry lies in a table of the sentry's block. The first barrier makes the zeroes
    // visible before the entry; the new entry is seen by the walker after the second. An entry
    // that was invalid is never in a TLB.
    unsafe {
        asm!("dsb ishst", options(nostack));
        core::ptr::write_volatile(e, (POOL_BASE + block * BLOCK) | attrs);
        asm!("dsb ishst", "isb", options(nostack));
    }
    LAST_BACKED.store(block_va + 1, Ordering::Relaxed);
}

/// What a translation fault's backing came to under the lock.
enum Backing {
    /// Backed, or not (`None`: the pool or the tables are full).
    Done(Option<()>),
    /// A pool block used before was taken for the fault's slot, which nothing names yet: it is
    /// zeroed after the lock is let go, then named under the lock again.
    Zero(u64),
}

/// Backs the block of `va` for the program's translation fault with `attrs`, as `back_as` does,
/// except that a pool block used before is not zeroed under the lock when the caller holds it: it
/// is given back to the caller to zero while it is still the caller's alone.
fn back_fault_with(va: u64, attrs: u64) -> Backing {
    let block_va = va / BLOCK * BLOCK;
    if !deferred(slot()).holds || LAST_BACKED.load(Ordering::Relaxed) == block_va + 1 || block_va == 0 {
        return Backing::Done(back_as(va, attrs));
    }
    let Some(e) = entry(va, true) else {
        return Backing::Done(None);
    };
    let desc = read_entry(e as u64);
    if desc & 0b11 != 0b00 {
        // A block or a table slot: what `back_as` does already.
        return Backing::Done(back_as(va, attrs));
    }
    if desc & GUARD != 0 {
        return Backing::Done(None);
    }
    let Some(taken) = pool().take() else {
        return Backing::Done(None);
    };
    let block = u64::from(taken.block);
    mark_dirty(block);
    if !taken.zero {
        name_block(e, block, attrs, block_va);
        return Backing::Done(Some(()));
    }
    Backing::Zero(block)
}

/// Names pool block `block`, zeroed after the lock, for the program's fault on `far`, with the
/// lock taken again: unless the thread's process ended, the address is no longer mapped, its
/// protections changed, or another thread backed the slot meanwhile, when the block goes back.
#[inline(never)]
fn finish_fault(far: u64, block: u64, attrs: u64) -> u64 {
    let guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        free_block(block as u32);
        return 1;
    };
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        free_block(block as u32);
        drop(guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    if sentry.prot_at(far).map_or(true, |p| p == 0) {
        free_block(block as u32);
        return 1;
    }
    let expected = sentry.block_prot(far / BLOCK * BLOCK).map(|bp| block_attrs(u64::from(bp)));
    let Some(e) = entry(far, true) else {
        free_block(block as u32);
        return 1;
    };
    if read_entry(e as u64) & 0b11 != 0b00 || far < BLOCK || expected != Some(attrs) {
        free_block(block as u32);
        return 0;
    }
    name_block(e, block, attrs, far / BLOCK * BLOCK);
    0
}

/// Takes the block of `va` back into the pool: its entry is cleared and its TLB entry removed.
fn unback(va: u64) {
    let Some(e) = entry(va, false) else {
        return;
    };
    // SAFETY: the entry lies in a table of the sentry's block.
    let desc = unsafe { core::ptr::read_volatile(e) };
    if desc & 0b11 == TABLE_DESC {
        LAST_BACKED.store(0, Ordering::Relaxed);
        unback_table(e, desc, va);
        return;
    }
    if desc & 0b11 != BLOCK_DESC {
        return;
    }
    LAST_BACKED.store(0, Ordering::Relaxed);
    // SAFETY: as above; after the barriers and the invalidation no TLB holds the old entry.
    unsafe {
        core::ptr::write_volatile(e, 0);
        asm!(
            "dsb ishst",
            "tlbi vaae1is, {}",
            "dsb ish",
            "isb",
            in(reg) va >> 12,
            options(nostack),
        );
    }
    free_block(((desc & ADDRESS) - POOL_BASE) as u32 / BLOCK as u32);
}

/// Records that the world has used pool block `block`, for the host's clear.
fn mark_dirty(block: u64) {
    let dirty = (DIRTY + block / 64 * 8) as *mut u64;
    // SAFETY: the dirty set lies in the sentry's block.
    unsafe { core::ptr::write_volatile(dirty, core::ptr::read_volatile(dirty) | 1 << (block % 64)) };
}

/// Records that pool block `block` is the sentry's own memory, for the host's clear.
fn mark_sparse(block: u64) {
    let sparse = (SPARSE + block / 64 * 8) as *mut u64;
    // SAFETY: the sparse set lies in the sentry's block.
    unsafe { core::ptr::write_volatile(sparse, core::ptr::read_volatile(sparse) | 1 << (block % 64)) };
}

// Only the holder sets this diagnostic while dispatching a call.
#[cfg(feature = "counts")]
static DISPATCH: AtomicU64 = AtomicU64::new(u64::MAX);

/// Makes the block of `va`, which is backed, one the calling space may write. A block
/// no `fork` shares is as it was. A shared block is read-only in each space that maps it: the
/// last space to write it takes it over, and any other gets a copy in a block of its own.
/// `None` when the block is not backed, or the pool has none left for the copy.
fn make_writable(va: u64) -> Option<()> {
    let e = entry(va, false)?;
    // SAFETY: the entry lies in a table of the sentry's block.
    let desc = unsafe { core::ptr::read_volatile(e) };
    if desc & 0b11 == TABLE_DESC {
        return make_page_writable(physmap_of(desc & ADDRESS), va);
    }
    if desc & 0b11 != BLOCK_DESC || desc & PROT_RO != 0 {
        return None;
    }
    if desc & COW == 0 {
        return Some(());
    }
    let block = ((desc & ADDRESS) - POOL_BASE) / BLOCK;
    if !pool().is_shared(block as u32) {
        // The other spaces have copied or let go of it: this one holds it alone.
        write_entry(e as u64, desc & !(AP_RO | COW));
        // SAFETY: barriers and a TLB invalidation change no data. A stale read-only entry only
        // makes a later write fault once more, and that fault finds the entry writable.
        unsafe { asm!("dsb ishst", "tlbi vaae1is, {}", "dsb ish", "isb", in(reg) va >> 12, options(nostack)) };
        return Some(());
    }
    let taken = pool().take_for(Origin::Copy)?;
    let copy = u64::from(taken.block);
    mark_dirty(copy);
    #[cfg(feature = "counts")]
    counts::add(counts::LOCKED_COPY + match DISPATCH.load(Ordering::Relaxed) {
        nr::READ | nr::READV | nr::PREAD64 => 0,
        nr::FSTAT | nr::NEWFSTATAT | nr::STATX => 1,
        nr::CLOCK_GETTIME | nr::GETTIMEOFDAY => 2,
        nr::GETRANDOM => 3,
        nr::CLONE | nr::CLONE3 => 4,
        nr::EXECVE | nr::EXECVEAT => 5,
        nr::MMAP | nr::MUNMAP | nr::BRK => 6,
        nr::WAIT4 | nr::WAITID => 7,
        _ => 8,
    }, 1);
    copy_block(block, copy);
    name_copy(e, va, desc, copy);
    free_block(block as u32);
    Some(())
}

/// Copies pool block `source` into pool block `copy` through the physmap, and cleans the copy for
/// code, which the program may fetch from a block it never fetched from.
#[inline(never)]
fn copy_block(source: u64, copy: u64) {
    counts::add(counts::BLOCK_COPIES, 1);
    let _t = counts::span(counts::BLOCK_COPY_TICKS);
    // SAFETY: both blocks are in the pool, reached through the physmap, which every space maps for
    // EL1; the copy is a block no space maps, and the source is read-only in every space that
    // maps it, or pinned while a copy after the lock reads it.
    unsafe {
        core::ptr::copy_nonoverlapping(
            (PHYSMAP + source * BLOCK) as *const u8,
            (PHYSMAP + copy * BLOCK) as *mut u8,
            BLOCK as usize,
        );
    }
    sync_code_range(PHYSMAP + copy * BLOCK, BLOCK as usize);
}

/// Makes entry `e` of `va`, which is `desc`, name pool block `copy`, writable. The address changes,
/// so the entry is made invalid and its TLB entries are removed before the new one is written: no
/// walker sees both (break before make).
#[inline(never)]
fn name_copy(e: *mut u64, va: u64, desc: u64, copy: u64) {
    let attrs = desc & !(ADDRESS | AP_RO | COW);
    // SAFETY: the entry lies in a table of the sentry's block; the other vCPUs of the space that
    // fault meanwhile wait for the lock, which the caller holds.
    unsafe {
        core::ptr::write_volatile(e, 0);
        asm!("dsb ishst", "tlbi vaae1is, {}", "dsb ish", "isb", in(reg) va >> 12, options(nostack));
        core::ptr::write_volatile(e, (POOL_BASE + copy * BLOCK) | attrs);
        asm!("dsb ishst", "isb", options(nostack));
    }
}

/// What a program's write to a block a `fork` shares came to under the lock.
enum Writing {
    /// Made writable, or not (`None`: not backed, or the pool is full).
    Done(Option<()>),
    /// The block `source`, which entry `desc` names, is still shared: pool block `copy` was taken
    /// for the copy, which nothing names yet, and `source` is pinned. The copy is made after the
    /// lock is let go, then named under the lock again.
    Copy { source: u64, copy: u64, desc: u64, seen: Seen },
}

/// Makes the block of `va` writable for the program's write fault, as `make_writable` does, except
/// that a block still shared is not copied under the lock when the caller holds it: the copy and
/// the pinned source are given back to the caller, to copy while the copy is its alone.
fn writable_fault(va: u64) -> Writing {
    if !deferred(slot()).holds {
        return Writing::Done(make_writable(va));
    }
    let Some(e) = entry(va, false) else {
        return Writing::Done(None);
    };
    let desc = read_entry(e as u64);
    if desc & 0b11 != BLOCK_DESC || desc & COW == 0 || desc & PROT_RO != 0 {
        return Writing::Done(make_writable(va));
    }
    let source = ((desc & ADDRESS) - POOL_BASE) / BLOCK;
    if !pool().is_shared(source as u32) {
        return Writing::Done(make_writable(va));
    }
    let Some(taken) = pool().take_for(Origin::Copy) else {
        return Writing::Done(None);
    };
    let copy = u64::from(taken.block);
    mark_dirty(copy);
    // The source is not freed or shared by a `fork` until the pin goes, so no space
    // lets go of it while it is copied, and none writes it.
    PINS[source as usize].fetch_add(1, Ordering::Relaxed);
    let seen = Seen::of(source);
    Writing::Copy { source, copy, desc, seen }
}

/// What a copy made after the lock checks when the lock is taken again: when its source
/// last became free, and the world's `fork`s. The source is pinned while it is copied, so it is not
/// freed, let go of by another space, or shared by a `fork` until the copy is made.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Seen {
    freed_at: u64,
    forks: u64,
}

impl Seen {
    /// The reading for block `source`, under the lock.
    fn of(source: u64) -> Seen {
        Seen { freed_at: pool().freed_at(source as u32), forks: FORKS.load(Ordering::Relaxed) }
    }
}

/// Names pool block `copy`, a copy of block `source` made after the lock, for the program's write
/// fault on `far`, with the lock taken again: unless the thread's process ended, the entry no
/// longer is `desc`, the source was freed (and may have been used again), or a `fork` was made
/// (another thread may have taken the block over, written it, and the `fork` marked it shared
/// again), when the copy goes back and the write runs again. Gives what `sentry_abort`
/// gives.
#[inline(never)]
fn finish_copy(far: u64, source: u64, copy: u64, desc: u64, seen: Seen) -> u64 {
    // The source's pin goes before the lock is taken: a vCPU that frees the source waits for it
    // while it holds the lock.
    PINS[source as usize].fetch_sub(1, Ordering::Release);
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        free_block(copy as u32);
        return 1;
    };
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        free_block(copy as u32);
        drop(_guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    let moved = Seen::of(source) != seen;
    let Some(e) = entry(far, false).filter(|&e| !moved && read_entry(e as u64) == desc) else {
        counts::add(counts::BLOCK_COPIES_DROPPED, 1);
        free_block(copy as u32);
        return 0;
    };
    name_copy(e, far, desc, copy);
    free_block(source as u32);
    0
}

/// Makes every block of `[addr, addr + len)`, which is backed, writable.
fn writable_range(addr: u64, len: u64) -> Option<()> {
    let mut at = addr;
    while at < addr + len {
        make_writable(at)?;
        // A slot that is a level 3 table is made writable a page at a time.
        at = if table_of(at).is_some() { (at / PAGE + 1) * PAGE } else { (at / BLOCK + 1) * BLOCK };
    }
    Some(())
}

/// Backs every block of `[addr, addr + len)` and makes each one the calling space may write.
fn back_range_mut(addr: u64, len: u64) -> Option<()> {
    back_range(addr, len)?;
    if COW_LIVE.load(Ordering::Relaxed)
        || L3_LIVE.load(Ordering::Relaxed)
        || RO_LIVE.load(Ordering::Relaxed)
    {
        writable_range(addr, len)?;
    }
    Some(())
}

/// Backs every block of `[addr, addr + len)`, which lies in the program's memory.
fn back_range(addr: u64, len: u64) -> Option<()> {
    // The sentry reads or writes the program's memory: what this call asked to be zeroed is
    // zeroed first, so its bytes are not wiped after it, or read before it.
    deferred(slot()).run(false);
    let end = addr + len;
    let mut at = addr / BLOCK * BLOCK;
    while at < end {
        match table_of(at) {
            // Only the pages of the range are asked for.
            Some(l3) => back_pages(l3, addr.max(at), end.min(at + BLOCK))?,
            None => back(addr.max(at))?,
        }
        at += BLOCK;
    }
    Some(())
}

/// The physmap's address of the guest physical address `ipa`, in the pool.
fn physmap_of(ipa: u64) -> u64 {
    PHYSMAP + (ipa - POOL_BASE)
}

/// The pool block that a page entry names.
fn block_of(desc: u64) -> u64 {
    ((desc & ADDRESS) - POOL_BASE) / BLOCK
}

/// A zeroed level 3 table, as its guest physical address: a free one, or one of a pool block cut
/// into tables when none is free. `None` when the pool or the table blocks run out.
fn take_l3() -> Option<u64> {
    loop {
        if let Some((w, word)) = L3_FREE.iter().enumerate().find(|(_, w)| w.load(Ordering::Relaxed) != 0) {
            let bits = word.load(Ordering::Relaxed);
            let i = u64::from(bits.trailing_zeros());
            word.store(bits & !(1 << i), Ordering::Relaxed);
            let n = w as u64 * 64 + i;
            let block = L3_BLOCK[(n / L3_PER_BLOCK as u64) as usize].load(Ordering::Relaxed) - 1;
            let ipa = POOL_BASE + block * BLOCK + (n % L3_PER_BLOCK as u64) * PAGE;
            // SAFETY: the table lies in a pool block the sentry holds for tables, reached through
            // the physmap; no entry names it.
            unsafe { core::ptr::write_bytes(physmap_of(ipa) as *mut u8, 0, PAGE as usize) };
            return Some(ipa);
        }
        cut_l3_block()?;
    }
}

/// Cuts a pool block into 512 free level 3 tables. `None` when the pool or the table
/// blocks run out.
fn cut_l3_block() -> Option<()> {
    let k = L3_BLOCK.iter().position(|b| b.load(Ordering::Relaxed) == 0)?;
    let block = u64::from(pool().take_for(Origin::L3)?.block);
    // Each table is zeroed when it is handed out, so the block's old bytes need no clearing.
    mark_dirty(block);
    counts::add(counts::TABLE_BLOCKS, 1);
    L3_BLOCK[k].store(block + 1, Ordering::Relaxed);
    for word in &L3_FREE[k * L3_PER_BLOCK / 64..(k + 1) * L3_PER_BLOCK / 64] {
        word.store(u64::MAX, Ordering::Relaxed);
    }
    Some(())
}

/// Gives the level 3 table at guest physical address `ipa` back.
fn free_l3(ipa: u64) {
    let block = (ipa - POOL_BASE) / BLOCK;
    let Some(k) = L3_BLOCK.iter().position(|b| b.load(Ordering::Relaxed) == block + 1) else {
        fault();
    };
    let n = k * L3_PER_BLOCK + ((ipa % BLOCK) / PAGE) as usize;
    let word = &L3_FREE[n / 64];
    word.store(word.load(Ordering::Relaxed) | 1 << (n % 64), Ordering::Relaxed);
}

/// Whether at least `n` level 3 tables can be had, taking table blocks for them now.
fn reserve_l3(n: usize) -> bool {
    // New blocks are cut while too few tables are free, even when some are.
    while L3_FREE.iter().map(|w| w.load(Ordering::Relaxed).count_ones() as usize).sum::<usize>() < n {
        if cut_l3_block().is_none() {
            return false;
        }
    }
    true
}

/// The level 3 table of the slot of `va`, as the address the sentry writes it at, when the slot is
/// one.
fn table_of(va: u64) -> Option<u64> {
    if !L3_LIVE.load(Ordering::Relaxed) {
        return None;
    }
    let desc = read_entry(entry(va, false)? as u64);
    (desc & 0b11 == TABLE_DESC).then(|| physmap_of(desc & ADDRESS))
}

/// The entry of the page of `va` in the level 3 table `l3`.
fn page_entry(l3: u64, va: u64) -> u64 {
    l3 + ((va >> 12) & 511) * 8
}

/// Whether page entry `p` names nothing and is not a guard page (default RW or PROT_HINT).
fn unbacked_page(p: u64) -> bool {
    p & 0b11 != PAGE_DESC && p & GUARD == 0
}

/// Whether page entry `p` names a valid page of its slot's block.
fn block_page(p: u64) -> bool {
    p & 0b11 == PAGE_DESC && p & FILE == 0
}

/// Whether page entry `p` holds a reference to its slot's pool block (valid or PROT_NONE guard).
fn has_pool_block(p: u64) -> bool {
    block_page(p) || (p & GUARD != 0 && p & FILE == 0 && (p & ADDRESS) >= POOL_BASE)
}

/// Makes the level 2 entry `e` of the first block a slot whose level 3 table leaves the pages below
/// `PROGRAM_LOW` unmapped: a block it named has its other pages named in the table, with its
/// attributes. `None` when no table can be had; the entry is then as it was.
fn guard_first_block(e: u64) -> Option<u64> {
    let ipa = take_l3()?;
    let l3 = physmap_of(ipa);
    let desc = read_entry(e);
    for i in 0..512 {
        let page = if i < GUARD_PAGES {
            GUARD
        } else if desc & 0b11 == BLOCK_DESC {
            ((desc & ADDRESS) + i * PAGE) | (desc & !(ADDRESS | 0b11)) | PAGE_DESC
        } else if desc & 0b11 == 0 && desc != 0 {
            desc
        } else {
            0
        };
        write_entry(l3 + i * 8, page);
    }
    L3_LIVE.store(true, Ordering::Relaxed);
    LAST_BACKED.store(0, Ordering::Relaxed);
    if desc & 0b11 == BLOCK_DESC {
        write_entry(e, 0);
        forget_page(0);
    }
    // SAFETY: the table is written before the walker can see it.
    unsafe { asm!("dsb ishst", options(nostack)) };
    write_entry(e, ipa | TABLE_DESC);
    // SAFETY: the walker sees the new entry after this.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    Some(l3)
}

/// Ensures the 2 MiB slot at `slot_va` has a level 3 table and returns its physmap address.
fn ensure_l3(slot_va: u64) -> Option<u64> {
    let e = entry(slot_va, true)? as u64;
    let desc = read_entry(e);
    if desc & 0b11 == TABLE_DESC {
        return Some(physmap_of(desc & ADDRESS));
    }
    if slot_va == 0 {
        return guard_first_block(e);
    }
    let ipa = take_l3()?;
    let l3 = physmap_of(ipa);
    if desc & 0b11 == BLOCK_DESC {
        let attrs = (desc & !(ADDRESS | 0b11)) | PAGE_DESC;
        for i in 0..512 {
            write_entry(l3 + i * 8, ((desc & ADDRESS) + i * PAGE) | attrs);
        }
        write_entry(e, 0);
        forget_asid(LAST_SPACE.load(Ordering::Relaxed) >> ASID_SHIFT);
    } else if desc != 0 {
        for i in 0..512 {
            write_entry(l3 + i * 8, desc);
        }
    }
    L3_LIVE.store(true, Ordering::Relaxed);
    LAST_BACKED.store(0, Ordering::Relaxed);
    // SAFETY: the table is written before the walker can see it.
    unsafe { asm!("dsb ishst", options(nostack)) };
    write_entry(e, ipa | TABLE_DESC);
    // SAFETY: the walker sees the new entry after this.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    Some(l3)
}

/// The slot's pool block in the level 3 table `l3` and whether it is copy-on-write shared, if any
/// entry (valid or pool-backed PROT_NONE guard) references it.
fn slot_block(l3: u64) -> Option<(u64, bool)> {
    (0..512)
        .map(|i| read_entry(l3 + i * 8))
        .find(|&e| has_pool_block(e))
        .map(|e| (block_of(e), e & COW != 0))
}

/// The pages of the slot whose entries in the level 3 table `l3` name something, a bit each.
fn valid_pages(l3: u64) -> [u64; 8] {
    let mut mask = [0u64; 8];
    for i in 0..512 {
        if read_entry(l3 + i * 8) & 0b11 == PAGE_DESC {
            mask[(i / 64) as usize] |= 1 << (i % 64);
        }
    }
    mask
}

/// More pages than this are forgotten with the space's whole ASID: one invalidation, where a page
/// at a time is a broadcast each.
const FORGET_BY_PAGE: u32 = 32;

/// Removes the translations of the pages in `mask` of the slot at `slot_va` on every vCPU, and the
/// slot's cached table entry: by page for a few, by the calling space's ASID for more.
fn forget_pages(slot_va: u64, mask: &[u64; 8]) {
    counts::add(counts::PAGE_FORGETS, 1);
    let _t = counts::span(counts::PAGE_FORGET_TICKS);
    let count: u32 = mask.iter().map(|w| w.count_ones()).sum();
    // SAFETY: barriers and TLB invalidations change no data.
    unsafe {
        asm!("dsb ishst", options(nostack));
        // Any address of the slot removes the cached level 2 entry the walk used for it.
        asm!("tlbi vaae1is, {}", in(reg) slot_va >> 12, options(nostack));
        if count > FORGET_BY_PAGE {
            asm!("tlbi aside1is, {}", in(reg) LAST_SPACE.load(Ordering::Relaxed) & !ADDRESS & (0xffff << ASID_SHIFT), options(nostack));
        } else {
            for (w, &word) in mask.iter().enumerate() {
                let mut bits = word;
                while bits != 0 {
                    let i = w as u64 * 64 + u64::from(bits.trailing_zeros());
                    bits &= bits - 1;
                    asm!("tlbi vaae1is, {}", in(reg) (slot_va + i * PAGE) >> 12, options(nostack));
                }
            }
        }
        asm!("dsb ish", "isb", options(nostack));
    }
}

/// Removes the translation of the page at `va` on every vCPU.
fn forget_page(va: u64) {
    // SAFETY: barriers and a TLB invalidation change no data.
    unsafe { asm!("dsb ishst", "tlbi vaae1is, {}", "dsb ish", "isb", in(reg) va >> 12, options(nostack)) };
}

/// Gives the slot of the level 3 table `l3` its block (reusing any pool block the slot already
/// holds, or taking a fresh/zeroed pool block), mapping every unbacked non-guard page with its
/// recorded protection hint or default RW+NX attributes.
fn fill_slot(l3: u64) -> Option<u64> {
    let (block, cow_bits) = if let Some((block, is_cow)) = slot_block(l3) {
        (block, if is_cow { AP_RO | COW } else { 0 })
    } else {
        counts::add(counts::SLOT_FILLS, 1);
        let taken = pool().take_for(Origin::Slot)?;
        let block = u64::from(taken.block);
        mark_dirty(block);
        if taken.zero {
            zero_blocks(PHYSMAP + block * BLOCK, BLOCK as usize);
        }
        // SAFETY: the barrier makes the zeroes visible before any entry names the block.
        unsafe { asm!("dsb ishst", options(nostack)) };
        (block, 0)
    };
    for i in 0..512 {
        let e = l3 + i * 8;
        let old = read_entry(e);
        if unbacked_page(old) {
            let attrs = if old & PROT_HINT != 0 {
                if old & PROT_RO != 0 {
                    RO_LIVE.store(true, Ordering::Relaxed);
                }
                (PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | (old & (AP_RO | PROT_RO | UXN))
            } else {
                PAGE_ATTRS
            };
            write_entry(e, (POOL_BASE + block * BLOCK + i * PAGE) | attrs | cow_bits);
        }
    }
    // SAFETY: the entries were invalid, so no TLB holds them; the walker sees them after this.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    Some(block)
}

/// Makes the slot's block of the level 3 table `l3`, at the slot `slot_va`, the calling space's
/// own (for a slot that is a table), preserving per-page `PROT_RO`, `UXN`, and pool-backed
/// `GUARD` entries.
fn own_slot_block(l3: u64, slot_va: u64) -> Option<()> {
    let Some((block, is_cow)) = slot_block(l3) else {
        return Some(());
    };
    if !is_cow {
        return Some(());
    }
    if !pool().is_shared(block as u32) {
        for i in 0..512 {
            let e = read_entry(l3 + i * 8);
            if block_page(e) {
                let clear = if e & PROT_RO != 0 { COW } else { AP_RO | COW };
                write_entry(l3 + i * 8, e & !clear);
            } else if has_pool_block(e) {
                write_entry(l3 + i * 8, e & !COW);
            }
        }
        // A stale read-only entry only makes a later write fault once more.
        forget_pages(slot_va, &valid_pages(l3));
        return Some(());
    }
    let taken = pool().take_for(Origin::Copy)?;
    let copy = u64::from(taken.block);
    mark_dirty(copy);
    counts::add(counts::SLOT_BLOCK_COPIES, 1);
    // SAFETY: both blocks are in the pool, reached through the physmap; the copy is a block no
    // space maps, and the original is read-only in every space.
    unsafe {
        core::ptr::copy_nonoverlapping((PHYSMAP + block * BLOCK) as *const u8, (PHYSMAP + copy * BLOCK) as *mut u8, BLOCK as usize);
    }
    sync_code_range(PHYSMAP + copy * BLOCK, BLOCK as usize);
    // Break before make: save per-page attributes (bit 0 = valid block_page, bit 1 = pool-backed
    // GUARD, bit 2 = PROT_RO, bit 3 = UXN) before invalidating valid entries.
    let mut saved = [0u8; 512];
    let mut mask = [0u64; 8];
    for (i, slot) in saved.iter_mut().enumerate() {
        let e = read_entry(l3 + i as u64 * 8);
        if block_page(e) {
            let mut flags = 1u8;
            if e & PROT_RO != 0 {
                flags |= 4;
            }
            if e & UXN != 0 {
                flags |= 8;
            }
            *slot = flags;
            write_entry(l3 + i as u64 * 8, 0);
            mask[i / 64] |= 1 << (i % 64);
        } else if has_pool_block(e) {
            *slot = 2;
        }
    }
    forget_pages(slot_va, &mask);
    for (i, &flags) in saved.iter().enumerate() {
        let ipa = POOL_BASE + copy * BLOCK + i as u64 * PAGE;
        if flags & 1 != 0 {
            let mut attrs = PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG;
            if flags & 4 != 0 {
                attrs |= AP_RO | PROT_RO;
            }
            if flags & 8 != 0 {
                attrs |= UXN;
            }
            write_entry(l3 + i as u64 * 8, ipa | attrs);
        } else if flags & 2 != 0 {
            write_entry(l3 + i as u64 * 8, ipa | GUARD);
        }
    }
    // SAFETY: the walker sees the new entries after this.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    free_block(block as u32);
    Some(())
}

/// Makes the page of `va`, in a slot whose level 3 table is `l3`, one the calling space may write.
/// Refuses guard (`PROT_NONE`) and read-only (`PROT_RO`) pages.
fn make_page_writable(l3: u64, va: u64) -> Option<()> {
    let pe = page_entry(l3, va);
    let desc = read_entry(pe);
    if desc & GUARD != 0 || desc & PROT_RO != 0 {
        return None;
    }
    if unbacked_page(desc) {
        fill_slot(l3)?;
    }
    let desc = read_entry(pe);
    if desc & GUARD != 0 || desc & PROT_RO != 0 {
        return None;
    }
    if desc & (FILE | COW) == 0 {
        return Some(());
    }
    let slot_va = va / BLOCK * BLOCK;
    own_slot_block(l3, slot_va)?;
    if desc & FILE == 0 {
        return Some(());
    }
    // A slot with no block gets one, and every page that names nothing names it; when every page
    // is a file's, this page's copy is the first to name it.
    let block = match slot_block(l3) {
        Some((block, _)) => block,
        None => fill_slot(l3)?,
    };
    copy_file_page(pe, va, block)
}

/// Copies the image's page that entry `pe` names into pool block `block`, at `va`'s offset in its
/// slot, and makes the entry name the copy, writable (preserving its `UXN` bit).
fn copy_file_page(pe: u64, va: u64, block: u64) -> Option<()> {
    counts::add(counts::PAGE_COPIES, 1);
    let _t = counts::span(counts::PAGE_COPY_TICKS);
    let desc = read_entry(pe);
    let to = PHYSMAP + block * BLOCK + (va % BLOCK) / PAGE * PAGE;
    let start = counts::now();
    // SAFETY: the image's page is mapped at its own guest address, read-only, for the whole run;
    // the block's page is the slot's, under the file's page, and no entry names it.
    unsafe { core::ptr::copy_nonoverlapping((desc & ADDRESS) as *const u8, to as *mut u8, PAGE as usize) };
    let copied = counts::now();
    sync_code_range(to, PAGE as usize);
    let synced = counts::now();
    write_entry(pe, 0);
    forget_page(va);
    let attrs = (PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | (desc & UXN);
    write_entry(pe, (POOL_BASE + block * BLOCK + (va % BLOCK) / PAGE * PAGE) | attrs);
    // SAFETY: the walker sees the new entry after this.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    let end = counts::now();
    counts::add(counts::PAGE_DATA_TICKS, copied.wrapping_sub(start));
    counts::add(counts::PAGE_SYNC_TICKS, synced.wrapping_sub(copied));
    counts::add(counts::PAGE_REMAP_TICKS, end.wrapping_sub(synced));
    Some(())
}

/// Backs the pages of `[lo, hi)`, within one slot whose level 3 table is `l3`: fails immediately
/// if any page is a guard (`PROT_NONE` or null guard), otherwise ensures the slot has its block.
fn back_pages(l3: u64, lo: u64, hi: u64) -> Option<()> {
    let mut needs_fill = false;
    let mut at = lo / PAGE * PAGE;
    while at < hi {
        let p = read_entry(page_entry(l3, at));
        if p & GUARD != 0 {
            return None;
        }
        if p & 0b11 != PAGE_DESC {
            needs_fill = true;
        }
        at += PAGE;
    }
    if needs_fill {
        fill_slot(l3)?;
    }
    Some(())
}

/// Zeroes `[addr, addr + n)`, within one slot whose level 3 table is `l3`, through the physmap so
/// `PROT_RO`, `GUARD`, and unmapped entries in the range are cleared safely without faulting.
fn zero_pages(l3: u64, addr: u64, n: u64) -> Option<()> {
    let _t = counts::span(counts::ZERO_PAGES_TICKS);
    LAST_BACKED.store(0, Ordering::Relaxed);
    let (slot_va, end) = (addr / BLOCK * BLOCK, addr + n);
    let mut whole = [0u64; 8];
    let mut page = addr.div_ceil(PAGE) * PAGE;
    while page + PAGE <= end {
        let pe = page_entry(l3, page);
        let desc = read_entry(pe);
        if desc & 0b11 == PAGE_DESC && desc & FILE != 0 {
            write_entry(pe, 0);
            let i = (page - slot_va) / PAGE;
            whole[(i / 64) as usize] |= 1 << (i % 64);
        }
        page += PAGE;
    }
    if whole.iter().any(|&w| w != 0) {
        forget_pages(slot_va, &whole);
    }
    // Partial FILE pages at the edges (if addr or end is not page-aligned) must be materialized
    // into the slot's block before zeroing only the sub-page slice.
    for edge in [addr / PAGE * PAGE, (end - 1) / PAGE * PAGE] {
        let pe = page_entry(l3, edge);
        let desc = read_entry(pe);
        if desc & 0b11 == PAGE_DESC && desc & FILE != 0 {
            own_slot_block(l3, slot_va)?;
            let block = match slot_block(l3) {
                Some((block, _)) => block,
                None => fill_slot(l3)?,
            };
            copy_file_page(pe, edge, block)?;
        }
    }
    if let Some((_, is_cow)) = slot_block(l3) {
        if is_cow {
            own_slot_block(l3, slot_va)?;
        }
        if let Some((block, _)) = slot_block(l3) {
            let _t = counts::span(counts::RANGE_ZERO_TICKS);
            counts::add(counts::RANGE_ZERO_BYTES, n);
            zero_blocks(PHYSMAP + block * BLOCK + (addr - slot_va), n as usize);
        }
    }
    Some(())
}

/// Ensures an L2 `BLOCK_DESC` at `va` is owned exclusively by this space (performing COW if
/// shared, while preserving `PROT_RO` and `UXN`) and returns its pool block index.
fn own_l2_block(va: u64) -> Option<u64> {
    let e = entry(va, false)?;
    let desc = read_entry(e as u64);
    if desc & 0b11 != BLOCK_DESC {
        return None;
    }
    let block = ((desc & ADDRESS) - POOL_BASE) / BLOCK;
    if desc & COW == 0 {
        return Some(block);
    }
    let clear = if desc & PROT_RO != 0 { COW } else { AP_RO | COW };
    if !pool().is_shared(block as u32) {
        write_entry(e as u64, desc & !clear);
        // SAFETY: TLB invalidation for the block.
        unsafe { asm!("dsb ishst", "tlbi vaae1is, {}", "dsb ish", "isb", in(reg) va >> 12, options(nostack)) };
        return Some(block);
    }
    let taken = pool().take_for(Origin::Copy)?;
    let copy = u64::from(taken.block);
    mark_dirty(copy);
    copy_block(block, copy);
    let attrs = desc & !(ADDRESS | clear);
    // SAFETY: break-before-make on the L2 descriptor.
    unsafe {
        core::ptr::write_volatile(e, 0);
        asm!("dsb ishst", "tlbi vaae1is, {}", "dsb ish", "isb", in(reg) va >> 12, options(nostack));
        core::ptr::write_volatile(e, (POOL_BASE + copy * BLOCK) | attrs);
        asm!("dsb ishst", "isb", options(nostack));
    }
    free_block(block as u32);
    Some(copy)
}

/// Updates L3 page entries in `[at, hi)` within slot `slot_va` to enforce `prot_bits`.
fn protect_l3_range(l3: u64, slot_va: u64, at: u64, hi: u64, prot_bits: u64) {
    let rw = prot::READ | prot::WRITE;
    let mut stale = [0u64; 8];
    let mut sync_exec = false;
    let mut page = at;
    while page < hi {
        let pe = page_entry(l3, page);
        let old = read_entry(pe);
        let new = if prot_bits == 0 {
            if old & 0b11 == PAGE_DESC {
                (old & (ADDRESS | FILE | COW)) | GUARD
            } else if old & GUARD != 0 {
                old
            } else {
                GUARD
            }
        } else if old & 0b11 == PAGE_DESC {
            if old & FILE != 0 {
                let mut attrs = PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG | AP_RO | FILE;
                if prot_bits & prot::WRITE == 0 {
                    attrs |= PROT_RO;
                }
                if prot_bits & prot::EXEC == 0 {
                    attrs |= UXN;
                }
                (old & ADDRESS) | attrs
            } else {
                let cow = old & COW;
                let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                (old & ADDRESS) | page_attrs(prot_bits) | ro_cow
            }
        } else if old & GUARD != 0 && (old & FILE != 0 || (old & ADDRESS) >= POOL_BASE) {
            if old & FILE != 0 {
                let mut attrs = PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG | AP_RO | FILE;
                if prot_bits & prot::WRITE == 0 {
                    attrs |= PROT_RO;
                }
                if prot_bits & prot::EXEC == 0 {
                    attrs |= UXN;
                }
                (old & ADDRESS) | attrs
            } else {
                let cow = old & COW;
                let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                (old & ADDRESS) | page_attrs(prot_bits) | ro_cow
            }
        } else if prot_bits == rw {
            0
        } else {
            PROT_HINT | prot_extra(prot_bits)
        };
        if new != old {
            write_entry(pe, new);
            if old & 0b11 == PAGE_DESC {
                let i = (page - slot_va) / PAGE;
                stale[(i / 64) as usize] |= 1 << (i % 64);
            }
            if new & 0b11 == PAGE_DESC && new & UXN == 0 {
                sync_exec = true;
            }
        }
        page += PAGE;
    }
    if stale.iter().any(|&w| w != 0) {
        forget_pages(slot_va, &stale);
    } else {
        // SAFETY: ensure newly-valid entries are visible to the page table walker.
        unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    }
    if sync_exec {
        let mut page = at;
        while page < hi {
            let desc = read_entry(page_entry(l3, page));
            if desc & 0b11 == PAGE_DESC && desc & UXN == 0 {
                sync_code_range(page, PAGE as usize);
            }
            page += PAGE;
        }
    }
}

/// Gives back the slot of `va`, whose level 2 entry `e` names the level 3 table `desc`: its block,
/// its table and every translation of its pages.
fn unback_table(e: *mut u64, desc: u64, va: u64) {
    counts::add(counts::SLOT_UNBACKS, 1);
    let l3 = physmap_of(desc & ADDRESS);
    let block = slot_block(l3);
    let mask = valid_pages(l3);
    write_entry(e as u64, 0);
    forget_pages(va / BLOCK * BLOCK, &mask);
    if let Some((block, _)) = block {
        free_block(block as u32);
    }
    free_l3(desc & ADDRESS);
}

/// Names the image's pages from `image_addr` at `[addr, addr + len)` (`Memory::map_image`).
/// Every table it needs is had before anything changes, so `None` changes nothing.
fn map_image_pages(addr: u64, image_addr: u64, len: u64) -> Option<()> {
    let _t = counts::span(counts::MAP_IMAGE_TICKS);
    let end = addr + len;
    let mut needed = 0;
    let mut at = addr / BLOCK * BLOCK;
    while at < end {
        // The level 2 table of each GiB is made now, so it cannot run out below.
        let desc = read_entry(entry(at, true)? as u64);
        needed += usize::from(desc & 0b11 != TABLE_DESC);
        at += BLOCK;
    }
    if !reserve_l3(needed) {
        return None;
    }
    L3_LIVE.store(true, Ordering::Relaxed);
    LAST_BACKED.store(0, Ordering::Relaxed);
    let mut at = addr;
    while at < end {
        let slot_va = at / BLOCK * BLOCK;
        let hi = (slot_va + BLOCK).min(end);
        let e = entry(at, false)? as u64;
        let desc = read_entry(e);
        let l3 = if desc & 0b11 == TABLE_DESC {
            physmap_of(desc & ADDRESS)
        } else if slot_va == 0 {
            guard_first_block(e)?
        } else {
            let ipa = take_l3()?;
            let l3 = physmap_of(ipa);
            if desc & 0b11 == BLOCK_DESC {
                // The block's pages, with its attributes, so a block a `fork` shares stays shared.
                let attrs = (desc & !(ADDRESS | 0b11)) | PAGE_DESC;
                for i in 0..512 {
                    write_entry(l3 + i * 8, ((desc & ADDRESS) + i * PAGE) | attrs);
                }
                write_entry(e, 0);
                forget_page(slot_va);
            }
            // SAFETY: the table is written before the walker can see it.
            unsafe { asm!("dsb ishst", options(nostack)) };
            write_entry(e, ipa | TABLE_DESC);
            l3
        };
        let before = slot_block(l3).map(|(block, _)| block);
        let mut stale = [0u64; 8];
        let mut page = at;
        while page < hi {
            let pe = page_entry(l3, page);
            if read_entry(pe) & 0b11 == PAGE_DESC {
                write_entry(pe, 0);
                let i = (page - slot_va) / PAGE;
                stale[(i / 64) as usize] |= 1 << (i % 64);
            }
            page += PAGE;
        }
        if stale.iter().any(|&w| w != 0) {
            forget_pages(slot_va, &stale);
        }
        let mut page = at;
        while page < hi {
            write_entry(page_entry(l3, page), (image_addr + (page - addr)) | FILE_ATTRS);
            page += PAGE;
        }
        // SAFETY: the walker sees the new entries after this.
        unsafe { asm!("dsb ishst", "isb", options(nostack)) };
        // A block whose every page is now under a file's names nothing: it goes back.
        if let (Some(block), None) = (before, slot_block(l3)) {
            free_block(block as u32);
        }
        at = hi;
    }
    Some(())
}

/// The child's only thread is still starting. Its original entry stays read-only
/// during the copy. The ID word is written before the host starts the child.
struct ChildCopy {
    addr: u64,
    tid: u32,
    source: u64,
    copy: u64,
    desc: u64,
}

impl ChildCopy {
    fn abandon(self) {
        PINS[self.source as usize].fetch_sub(1, Ordering::Release);
        free_block(self.copy as u32);
    }

    #[inline(never)]
    fn finish(self, child: u32, space: u64) {
        counts::add(counts::BLOCK_COPIES_OUTSIDE, 1);
        copy_block(self.source, self.copy);
        // A vCPU dropping the source may be waiting with the lock held.
        PINS[self.source as usize].fetch_sub(1, Ordering::Release);
        let _guard = lock();
        // SAFETY: the sentry is borrowed anew under the lock after the copy.
        let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
            free_block(self.copy as u32);
            return;
        };
        let id = (space >> ASID_SHIFT) as u32;
        if sentry.thread_ending(child) || sentry.memory().ttbr_of(id) != space {
            free_block(self.copy as u32);
            return;
        }
        let parent = (ttbr0() >> ASID_SHIFT) as u32;
        let mem = sentry.memory_mut();
        mem.enter_space(id);
        // No other thread runs in this space yet. Recheck before publishing anyway.
        if let Some(e) = entry(self.addr, false).filter(|&e| read_entry(e as u64) == self.desc) {
            name_copy(e, self.addr, self.desc, self.copy);
            free_block(self.source as u32);
        } else {
            counts::add(counts::BLOCK_COPIES_DROPPED, 1);
            free_block(self.copy as u32);
        }
        if let Some(out) = mem.bytes_mut(self.addr, 4) {
            out.copy_from_slice(&self.tid.to_le_bytes());
        }
        mem.enter_space(parent);
    }
}

/// The guest's memory, as the addresses the host maps for it.
struct GuestMemory {
    child_copy: Option<ChildCopy>,
    image_len: u64,
    /// The block `execve` stages in, in the physmap, or 0.
    stage: u64,
    /// The level 1 table of each address space by ASID; 0 is the first space's, at `TABLES`.
    spaces: [u64; MAX_PROCS + 1],
    /// Whether the block of the spaces' records is backed.
    records: bool,
    /// Whether the block of inotify's watches is backed.
    watches: bool,
}

impl GuestMemory {
    fn inside(addr: u64, len: usize, (lo, hi): (u64, u64)) -> bool {
        addr >= lo && addr.checked_add(len as u64).is_some_and(|end| end <= hi)
    }

    /// The `TTBR0_EL1` of space `id`: its level 1 table and its ASID.
    fn ttbr_of(&self, id: u32) -> u64 {
        self.spaces.get(id as usize).map_or(0, |&l1| l1 | u64::from(id) << ASID_SHIFT)
    }

    fn in_stage(&self, addr: u64, len: usize) -> bool {
        self.stage != 0 && Self::inside(addr, len, (self.stage, self.stage + BLOCK))
    }

    /// Gives back the tables of a space whose `fork` ran out of tables.
    fn undo_fork(&mut self, l1: u64) {
        for i in (0..PHYSMAP_L1).filter(|&i| !shared_l1(i)) {
            let desc = read_entry(l1 + i * 8);
            if desc & 0b11 == TABLE_DESC {
                let l2 = desc & ADDRESS;
                // The copy's level 3 tables are its own; entry 0 of level 1 entry 1 is
                // the sentry's block.
                for j in u64::from(i == 1)..512 {
                    let e = read_entry(l2 + j * 8);
                    if e & 0b11 == TABLE_DESC {
                        free_l3(e & ADDRESS);
                    }
                }
                free_table(l2);
            }
        }
        free_table(l1);
    }
}

impl Memory for GuestMemory {
    fn defer_child_tid(&mut self, addr: u64, tid: u32) -> bool {
        if !deferred(slot()).holds || !in_program(addr, 4) || addr % BLOCK > BLOCK - 4 {
            return false;
        }
        let Some(e) = entry(addr, false) else { return false };
        let old = read_entry(e as u64);
        if old & 0b11 != BLOCK_DESC || old & COW == 0 || old & PROT_RO != 0 {
            return false;
        }
        let Writing::Copy { source, copy, desc, .. } = writable_fault(addr) else { return false };
        self.child_copy = Some(ChildCopy { addr, tid, source, copy, desc });
        true
    }

    fn align_large_mappings(&self) -> bool {
        compact_build()
    }

    fn host_link(&self, op: u64, args: [u64; 5]) -> i64 {
        host_link_call(op, args) as i64
    }

    fn boundary_open(&self) -> bool {
        read_u64(CONTROL_BOUNDARY) == 1
    }

    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
        let image = (IMAGE_BASE, IMAGE_BASE + self.image_len);
        if in_program(addr, len as u64) {
            back_range(addr, len as u64)?;
        } else if read_only_list().first() == Some(&poet_vm_linux::read_only::SINGLE_READ)
            || (!Self::inside(addr, len, image) && !self.in_stage(addr, len))
        {
            return None;
        }
        // SAFETY: the range lies in memory the guest maps for the whole run, backed above, or in
        // the staging block, a pool block mapped for EL1 in every space.
        Some(unsafe { core::slice::from_raw_parts(addr as *const u8, len) })
    }

    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
        if !in_program(addr, len as u64) {
            if self.in_stage(addr, len) {
                // SAFETY: the staging block is a pool block mapped for EL1 in every space, the
                // sentry's alone until `execve` gives it back.
                return Some(unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len) });
            }
            return None;
        }
        back_range_mut(addr, len as u64)?;
        // SAFETY: the range lies in the program's memory, backed and writable above, which only
        // the sentry's callers write while the program waits.
        Some(unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, len) })
    }

    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        // The image is mapped where the sentry reads it, so its bytes' address is the guest's.
        let addr = bytes.as_ptr() as u64;
        Self::inside(addr, bytes.len(), (IMAGE_BASE, IMAGE_BASE + self.image_len)).then_some(addr)
    }

    fn image_span(&self) -> Option<(u64, u64)> {
        Some((IMAGE_BASE, IMAGE_BASE + self.image_len))
    }

    fn map_image(&mut self, addr: u64, image_addr: u64, len: u64) -> Option<()> {
        let aligned = addr % PAGE == 0 && image_addr % PAGE == 0 && len % PAGE == 0 && len != 0;
        if !aligned || !in_program(addr, len) || !Self::inside(image_addr, len as usize, (IMAGE_BASE, IMAGE_BASE + self.image_len)) {
            return None;
        }
        map_image_pages(addr, image_addr, len)
    }

    /// Zeroes the backed parts of the range: a block not backed is zero when it is backed.
    fn zero(&mut self, addr: u64, len: usize) -> Option<()> {
        if !in_program(addr, len as u64) {
            return None;
        }
        let end = addr + len as u64;
        let mut at = addr;
        while at < end {
            let next = (at / BLOCK + 1) * BLOCK;
            let n = next.min(end) - at;
            if let Some(l3) = table_of(at) {
                zero_pages(l3, at, n)?;
            } else if backed(at) {
                // A block zeroed whole is let go of: it reads as zero when touched again, where it
                // is zeroed only if it was used before, and a shared one needs no copy first (ADR
                // 0038).
                if n == BLOCK {
                    unback(at);
                } else {
                    let block = own_l2_block(at)?;
                    // Zero through the physmap so PROT_RO blocks can be zeroed safely.
                    if !deferred(slot()).keep(block as u32, (at % BLOCK) as u32, n as u32) {
                        let _t = counts::span(counts::RANGE_ZERO_TICKS);
                        counts::add(counts::RANGE_ZERO_BYTES, n);
                        zero_blocks(PHYSMAP + block * BLOCK + at % BLOCK, n as usize);
                    }
                }
            }
            at += n;
        }
        Some(())
    }

    fn protect(&mut self, addr: u64, len: u64, prot_bits: u64) -> Option<()> {
        if len == 0 {
            return Some(());
        }
        if !addr.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || !in_program(addr, len) {
            return None;
        }
        deferred(slot()).run(false);
        LAST_BACKED.store(0, Ordering::Relaxed);
        let rw = prot::READ | prot::WRITE;
        if prot_bits != 0 && prot_bits & prot::WRITE == 0 {
            RO_LIVE.store(true, Ordering::Relaxed);
        }
        let end = addr.checked_add(len)?;
        let mut at = addr;
        while at < end {
            let slot_va = at / BLOCK * BLOCK;
            let hi = (slot_va + BLOCK).min(end);
            let whole = at == slot_va && hi == slot_va + BLOCK && slot_va != 0;
            let Some(e) = entry(slot_va, false) else {
                if prot_bits == rw {
                    at = hi;
                    continue;
                }
                let e = entry(slot_va, true)? as u64;
                if whole {
                    let hint = if prot_bits == 0 {
                        GUARD
                    } else {
                        PROT_HINT | prot_extra(prot_bits)
                    };
                    write_entry(e, hint);
                    at = hi;
                    continue;
                }
                let l3 = ensure_l3(slot_va)?;
                protect_l3_range(l3, slot_va, at, hi, prot_bits);
                at = hi;
                continue;
            };
            let desc = read_entry(e as u64);
            if desc & 0b11 == TABLE_DESC {
                let l3 = physmap_of(desc & ADDRESS);
                protect_l3_range(l3, slot_va, at, hi, prot_bits);
                at = hi;
                continue;
            }
            if whole {
                if desc & 0b11 == BLOCK_DESC {
                    if prot_bits == 0 {
                        let l3 = ensure_l3(slot_va)?;
                        protect_l3_range(l3, slot_va, at, hi, 0);
                    } else {
                        let cow = desc & COW;
                        let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                        let new_desc = (desc & ADDRESS) | block_attrs(prot_bits) | ro_cow;
                        if new_desc != desc {
                            write_entry(e as u64, new_desc);
                            // SAFETY: TLB invalidation for the 2 MiB block.
                            unsafe {
                                asm!(
                                    "dsb ishst",
                                    "tlbi vaae1is, {}",
                                    "dsb ish",
                                    "isb",
                                    in(reg) slot_va >> 12,
                                    options(nostack),
                                );
                            }
                            if prot_bits & prot::EXEC != 0 {
                                sync_code_range(slot_va, BLOCK as usize);
                            }
                        }
                    }
                } else {
                    let hint = if prot_bits == 0 {
                        GUARD
                    } else if prot_bits == rw {
                        0
                    } else {
                        PROT_HINT | prot_extra(prot_bits)
                    };
                    write_entry(e as u64, hint);
                }
                at = hi;
                continue;
            }
            if desc == 0 && prot_bits == rw {
                at = hi;
                continue;
            }
            if desc & 0b11 == BLOCK_DESC && prot_bits != 0 {
                let cow = desc & COW;
                let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                let desired = (desc & ADDRESS) | block_attrs(prot_bits) | ro_cow;
                if desired == desc {
                    at = hi;
                    continue;
                }
            }
            let l3 = ensure_l3(slot_va)?;
            protect_l3_range(l3, slot_va, at, hi, prot_bits);
            at = hi;
        }
        Some(())
    }

    fn unmap(&mut self, addr: u64, len: u64) {
        if len == 0 || !addr.is_multiple_of(PAGE) || !len.is_multiple_of(PAGE) || !in_program(addr, len) {
            return;
        }
        deferred(slot()).run(false);
        LAST_BACKED.store(0, Ordering::Relaxed);
        let Some(end) = addr.checked_add(len) else {
            return;
        };
        let mut at = addr;
        while at < end {
            let slot_va = at / BLOCK * BLOCK;
            let hi = (slot_va + BLOCK).min(end);
            let whole = at == slot_va && hi == slot_va + BLOCK;
            let Some(e) = entry(slot_va, false) else {
                at = hi;
                continue;
            };
            let desc = read_entry(e as u64);
            if desc & 0b11 == TABLE_DESC {
                let l3 = physmap_of(desc & ADDRESS);
                let before = slot_block(l3).map(|(b, _)| b);
                let mut stale = [0u64; 8];
                let mut page = at;
                while page < hi {
                    let pe = page_entry(l3, page);
                    let old = read_entry(pe);
                    if old != 0 {
                        write_entry(pe, 0);
                        if old & 0b11 == PAGE_DESC {
                            let i = (page - slot_va) / PAGE;
                            stale[(i / 64) as usize] |= 1 << (i % 64);
                        }
                    }
                    page += PAGE;
                }
                if stale.iter().any(|&w| w != 0) {
                    forget_pages(slot_va, &stale);
                }
                if let (Some(block), None) = (before, slot_block(l3)) {
                    free_block(block as u32);
                }
            } else if whole && desc & 0b11 == 0 && desc != 0 {
                write_entry(e as u64, 0);
            }
            at = hi;
        }
    }

    fn release(&mut self, addr: u64, len: u64) {
        // A release of whole blocks may start at the first block's start, below the program's
        // memory, whose guard pages name nothing.
        let (lo, hi) = (addr.max(PROGRAM_LOW.0), addr.saturating_add(len));
        if addr >= BLOCK && lo != addr || hi <= lo || !in_program(lo, hi - lo) {
            return;
        }
        let mut at = addr.div_ceil(BLOCK) * BLOCK;
        while at + BLOCK <= addr + len {
            unback(at);
            at += BLOCK;
        }
    }

    fn release_due(&mut self, now: u64) -> Option<Release> {
        pool().release_due(now)
    }

    /// Cleans the data cache to the point of unification over the range, then invalidates every
    /// instruction cache, as `CTR_EL0` says each is needed (IDC, bit 28; DIC, bit 29). A block of
    /// the pool used again may hold another program's code in the instruction cache.
    fn sync_code(&mut self, addr: u64, len: usize) {
        if in_program(addr, len as u64) {
            sync_code_range(addr, len);
        }
    }

    fn sigreturn_trampoline(&self) -> Option<u64> {
        Some(SIGRETURN_VA)
    }

    fn measure_ram(&self) -> Option<Ram> {
        let pool = pool();
        let used = pool.count_used() as u64 * BLOCK;
        // A deterministic world is told of a fixed memory, whatever the machine has.
        let total = match read_u64(CONTROL_RAM) {
            0 => pool.blocks() as u64 * BLOCK,
            fixed => fixed,
        };
        Some(Ram { total, free: total.saturating_sub(used) })
    }

    /// The records' block, backed for EL1 only when a process first needs a space of its own.
    fn space_records(&mut self) -> Option<&mut [Heap]> {
        if !self.records {
            back_as(RECORDS_VA, STACK_ATTRS)?;
            self.records = true;
        }
        // SAFETY: the block is backed above, for EL1 alone, by the level 1 entry every space
        // shares, and nothing else lies in it. Its bytes are zeroes or records the sentry wrote,
        // and every byte pattern is a `Heap`, whose fields are integers. The sentry reads a record
        // only after it wrote it, and holds the slice for one call, under the lock.
        Some(unsafe { core::slice::from_raw_parts_mut(RECORDS_VA as *mut Heap, MAX_PROCS) })
    }

    /// inotify's block, backed for EL1 only at the first ask.
    fn watch_area(&mut self) -> Option<&mut [u8]> {
        if !self.watches {
            back_as(WATCHES_VA, STACK_ATTRS)?;
            self.watches = true;
        }
        // SAFETY: the block is backed above, for EL1 alone, by the level 1 entry every space
        // shares, and nothing else lies in it. It is zeroes when first backed, and bytes have no
        // invalid pattern. The sentry holds the slice for one step of one call, under the lock.
        Some(unsafe { core::slice::from_raw_parts_mut(WATCHES_VA as *mut u8, INOTIFY_AREA) })
    }

    fn back_pipe(&mut self, pipe: usize) -> bool {
        pipe < PIPES && back_as(PIPES_VA + (pipe / PIPES_PER_BLOCK) as u64 * BLOCK, STACK_ATTRS).is_some()
    }

    fn pipe_copy(&mut self, pipe: usize, at: usize, addr: u64, len: usize, into_pipe: bool) -> Option<()> {
        if pipe >= PIPES || at + len > PIPE_SIZE || !in_program(addr, len as u64) {
            return None;
        }
        if into_pipe {
            back_range(addr, len as u64)?;
        } else {
            back_range_mut(addr, len as u64)?;
        }
        let buffer = (PIPES_VA + (pipe * PIPE_SIZE + at) as u64) as *mut u8;
        // SAFETY: the program's range is backed above, and the pipe's bytes lie in the pipes'
        // block, backed by `back_pipe` before the pipe exists; the two never overlap.
        unsafe {
            if into_pipe {
                core::ptr::copy_nonoverlapping(addr as *const u8, buffer, len);
            } else {
                core::ptr::copy_nonoverlapping(buffer, addr as *mut u8, len);
            }
        }
        Some(())
    }

    fn set_wait_word(&mut self, word: usize, value: u32) -> u64 {
        if word >= WAIT_WORDS {
            fault();
        }
        let at = WAIT_WORDS_AT + 4 * word as u64;
        // SAFETY: the word lies in the sentry's block, below the tables; the host reads it as an
        // atomic under its crew's lock.
        unsafe { core::ptr::write_volatile(at as *mut u32, value) };
        at
    }

    /// A pool block, reached through the physmap from any space.
    fn back_stage(&mut self, _gap: u64) -> Option<u64> {
        if self.stage != 0 {
            fault();
        }
        let taken = pool().take()?;
        let block = u64::from(taken.block);
        mark_dirty(block);
        let at = PHYSMAP + block * BLOCK;
        if taken.zero {
            zero_blocks(at, BLOCK as usize);
        }
        self.stage = at;
        Some(at)
    }

    fn release_stage(&mut self, at: u64) {
        if at == self.stage && at != 0 {
            self.stage = 0;
            free_block(((at - PHYSMAP) / BLOCK) as u32);
        }
    }

    /// A level 1 table of its own, sharing the first space's entries that every space shares,
    /// and a level 2 table for the sentry's block and the program's segments, whose first entry
    /// is the sentry's block. Its ASID's old TLB entries are removed.
    fn new_space(&mut self) -> Option<u32> {
        let asid = (1..self.spaces.len()).find(|&a| self.spaces[a] == 0)?;
        // The threads' stacks and the pipes have their table in the first space before it is
        // shared.
        entry(SENTRY_AREA, true)?;
        let l1 = take_table()?;
        let Some(l2) = take_table() else {
            free_table(l1);
            return None;
        };
        for i in (0..512).filter(|&i| shared_l1(i)) {
            write_entry(l1 + i * 8, read_entry(TABLES + i * 8));
        }
        write_entry(l2, read_entry(read_entry(TABLES + 8) & ADDRESS));
        write_entry(l1 + 8, l2 | TABLE_DESC);
        forget_asid(asid as u64);
        self.spaces[asid] = l1;
        SPACES_MADE.store(true, Ordering::Relaxed);
        Some(asid as u32)
    }

    /// A level 1 table of its own for a `fork`: the shared entries as every space has
    /// them, and for each of the calling space's level 2 tables a copy, in which every backed
    /// block of the program is shared with the calling space, read-only in both until one of them
    /// writes it. The calling space's stale translations are removed.
    fn fork_space(&mut self) -> Option<u32> {
        FORKS.fetch_add(1, Ordering::Relaxed);
        let asid = (1..self.spaces.len()).find(|&a| self.spaces[a] == 0)?;
        entry(SENTRY_AREA, true)?;
        let parent = ttbr0();
        let parent_l1 = parent & ADDRESS;
        let l1 = take_table()?;
        for i in (0..512).filter(|&i| shared_l1(i)) {
            write_entry(l1 + i * 8, read_entry(TABLES + i * 8));
        }
        // The copies of the level 2 tables, before anything is shared, so a table that runs out
        // leaves the calling space as it was.
        for i in (0..PHYSMAP_L1).filter(|&i| !shared_l1(i)) {
            let desc = read_entry(parent_l1 + i * 8);
            if desc & 0b11 != TABLE_DESC {
                continue;
            }
            let Some(l2) = take_table() else {
                self.undo_fork(l1);
                return None;
            };
            let from = desc & ADDRESS;
            for j in 0..512 {
                let e = read_entry(from + j * 8);
                // A slot that is a level 3 table gets a copy of it below.
                let level3 = j != 0 || i != 1;
                write_entry(l2 + j * 8, if level3 && e & 0b11 == TABLE_DESC { 0 } else { e });
            }
            write_entry(l1 + i * 8, l2 | TABLE_DESC);
            for j in u64::from(i == 1)..512 {
                let e = read_entry(from + j * 8);
                if e & 0b11 != TABLE_DESC {
                    continue;
                }
                let Some(ipa) = take_l3() else {
                    self.undo_fork(l1);
                    return None;
                };
                let (mine, copy) = (physmap_of(e & ADDRESS), physmap_of(ipa));
                for k in 0..512 {
                    write_entry(copy + k * 8, read_entry(mine + k * 8));
                }
                write_entry(l2 + j * 8, ipa | TABLE_DESC);
            }
        }
        for i in (0..PHYSMAP_L1).filter(|&i| !shared_l1(i)) {
            let (mine, copy) = (read_entry(parent_l1 + i * 8), read_entry(l1 + i * 8));
            if mine & 0b11 != TABLE_DESC {
                continue;
            }
            let (mine, copy) = (mine & ADDRESS, copy & ADDRESS);
            // Entry 0 of the table at level 1 entry 1 is the sentry's block, not the pool's.
            for j in u64::from(i == 1)..512 {
                let e = read_entry(mine + j * 8);
                if e & 0b11 == TABLE_DESC {
                    // The slot's block is shared, read-only in both until either writes it; the
                    // file's pages are the image's, read-only in both.
                    let (mine, copy) = (physmap_of(e & ADDRESS), physmap_of(read_entry(copy + j * 8) & ADDRESS));
                    if let Some((block, _)) = slot_block(mine) {
                        // A zeroing kept for after the lock ends before the block is shared.
                        unpin(block as u32);
                        if !pool().share(block as u32) {
                            fault();
                        }
                        for k in 0..512 {
                            let p = read_entry(mine + k * 8);
                            if block_page(p) {
                                write_entry(mine + k * 8, p | AP_RO | COW);
                                write_entry(copy + k * 8, p | AP_RO | COW);
                            } else if has_pool_block(p) {
                                write_entry(mine + k * 8, p | COW);
                                write_entry(copy + k * 8, p | COW);
                            }
                        }
                    }
                    continue;
                }
                if e & 0b11 != BLOCK_DESC {
                    continue;
                }
                let block = (((e & ADDRESS) - POOL_BASE) / BLOCK) as u32;
                unpin(block);
                if !pool().share(block) {
                    fault();
                }
                write_entry(mine + j * 8, e | AP_RO | COW);
                write_entry(copy + j * 8, e | AP_RO | COW);
            }
        }
        forget_asid(parent >> ASID_SHIFT);
        forget_asid(asid as u64);
        self.spaces[asid] = l1;
        SPACES_MADE.store(true, Ordering::Relaxed);
        COW_LIVE.store(true, Ordering::Relaxed);
        LAST_BACKED.store(0, Ordering::Relaxed);
        Some(asid as u32)
    }

    fn enter_space(&mut self, id: u32) {
        let l1 = self.spaces.get(id as usize).copied().unwrap_or(0);
        if l1 == 0 {
            fault();
        }
        let ttbr = l1 | u64::from(id) << ASID_SHIFT;
        // SAFETY: the new space maps the sentry's block, its stacks and statics as the old did,
        // with global entries, so the sentry runs on; the ASID's entries were removed when it was
        // made.
        unsafe { asm!("msr ttbr0_el1, {}", "isb", in(reg) ttbr, options(nostack)) };
        LAST_BACKED.store(0, Ordering::Relaxed);
        LAST_SPACE.store(ttbr, Ordering::Relaxed);
    }

    /// Gives back every block the space still maps and its tables; the shared entries are the
    /// first space's, and stay.
    fn drop_space(&mut self, id: u32) {
        let id = id as usize;
        let l1 = self.spaces.get(id).copied().unwrap_or(0);
        if id == 0 || l1 == 0 {
            return;
        }
        for i in (0..PHYSMAP_L1).filter(|&i| !shared_l1(i)) {
            let desc = read_entry(l1 + i * 8);
            if desc & 0b11 != TABLE_DESC {
                continue;
            }
            let l2 = desc & ADDRESS;
            // Entry 0 of the table at level 1 entry 1 is the sentry's block, not the pool's.
            for j in u64::from(i == 1)..512 {
                let e = read_entry(l2 + j * 8);
                if e & 0b11 == BLOCK_DESC {
                    free_block(((e & ADDRESS) - POOL_BASE) as u32 / BLOCK as u32);
                }
                if e & 0b11 == TABLE_DESC {
                    // A slot that is a level 3 table: its block and its table.
                    let l3 = physmap_of(e & ADDRESS);
                    if let Some((block, _)) = slot_block(l3) {
                        free_block(block as u32);
                    }
                    free_l3(e & ADDRESS);
                }
            }
            free_table(l2);
        }
        free_table(l1);
        self.spaces[id] = 0;
        forget_asid(id as u64);
        LAST_BACKED.store(0, Ordering::Relaxed);
    }
}

struct State {
    /// Made once, at the start; `ready` says it is. Not an `Option`, so the state is zeroes and
    /// lies in `.bss`, not in the binary the host copies into each world.
    sentry: MaybeUninit<Sentry<'static, GuestMemory>>,
    /// The image's shared images, opened by `start` to open the image with them (ADR kpw8); kept
    /// here, not on the start's stack, which holds the sentry while it is made.
    shared: [MaybeUninit<Image<'static>>; MAX_SHARED],
    ready: bool,
    start: u64,
    frequency: u64,
    /// Whether the host turned the ring on for this world.
    ring_on: bool,
    /// The sequence number of the last request this sentry made on the ring.
    ring_seq: u64,
}

impl State {
    fn sentry(&mut self) -> Option<&mut Sentry<'static, GuestMemory>> {
        // SAFETY: `ready` is set only after the sentry is written.
        self.ready.then(|| unsafe { self.sentry.assume_init_mut() })
    }
}

/// The sentry's state, touched only under `LOCK` (and by `start`, before any other thread).
struct Cell(UnsafeCell<State>);
// SAFETY: see the type's doc comment; no interrupts are taken.
unsafe impl Sync for Cell {}

static STATE: Cell = Cell(UnsafeCell::new(State {
    sentry: MaybeUninit::uninit(),
    shared: [const { MaybeUninit::uninit() }; MAX_SHARED],
    ready: false,
    start: 0,
    frequency: 0,
    ring_on: false,
    ring_seq: 0,
}));

fn read_u64(at: u64) -> u64 {
    // SAFETY: the control block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::read_volatile(at as *const u64) }
}

fn write_u64(at: u64, value: u64) {
    // SAFETY: the result block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::write_volatile(at as *mut u64, value) }
}

fn ticks() -> u64 {
    let v: u64;
    // SAFETY: reading the virtual counter has no effect.
    unsafe { asm!("mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack)) };
    v
}

/// The counter the world's clocks read at a call: the guest's, or in a deterministic world the
/// run's own, which moves a microsecond each call.
fn clock_ticks() -> u64 {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        let step = TICKS_PER_US.load(Ordering::Relaxed);
        RUN_TICKS.fetch_add(step, Ordering::Relaxed) + step
    } else {
        ticks()
    }
}

/// In a deterministic world, moves its counter on by `ns` nanoseconds: a sleep or a wait's time
/// limit that ran out.
fn pass_time(ns: u64) {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        let t = (u128::from(ns) * u128::from(frequency()) / 1_000_000_000).min(u128::from(u64::MAX / 2)) as u64;
        RUN_TICKS.fetch_add(t, Ordering::Relaxed);
    }
}

/// A futex wait on the host, which moves a deterministic world's counter on when its time limit
/// ran out. Gives the host's answer.
fn host_wait(addr: u64, value: u32, bitset: u32, timeout_ns: Option<u64>) -> u64 {
    let answer = host_thread_call(0, [addr, u64::from(value), u64::from(bitset), timeout_ns.unwrap_or(u64::MAX)]);
    if let Some(ns) = timeout_ns.filter(|_| answer as i64 == -errno::ETIMEDOUT) {
        pass_time(ns);
    }
    answer
}

fn frequency() -> u64 {
    let v: u64;
    // SAFETY: reading the counter frequency has no effect.
    unsafe { asm!("mrs {}, cntfrq_el0", out(reg) v, options(nomem, nostack)) };
    v
}

/// Ends the run with an unexpected condition: the host reports it as a fault.
/// Ends the run as out of memory when the pool has no block left, else as a fault.
fn fault_or_out_of_memory() -> ! {
    let pool = pool();
    if pool.count_used() >= pool.blocks() {
        write_u64(CONTROL_MEMORY_OUT, 1);
    }
    fault()
}

fn fault() -> ! {
    // SAFETY: `hvc` to the host, which ends the run.
    unsafe { asm!("hvc #2", options(noreturn)) }
}

/// Called by the vectors once, before the program runs: checks the control block, opens the
/// image (the host verified it before mapping it), and records the start tick.
#[unsafe(no_mangle)]
extern "C" fn sentry_start() {
    if read_u64(CONTROL) != MAGIC_CONTROL {
        fault();
    }
    let base = read_u64(CONTROL + 8);
    let len = read_u64(CONTROL + 16);
    if base != IMAGE_BASE || len == 0 || len > IMAGE_MAX {
        fault();
    }
    // SAFETY: the host maps `len` bytes of the image at IMAGE_BASE, read-only, for the whole run.
    let bytes = unsafe { core::slice::from_raw_parts(IMAGE_BASE as *const u8, len as usize) };
    // The image, and after it its base and its shared images when it has them, in the same range
    // (ADR kpw8).
    let (own, base_at, base_len) = (read_u64(CONTROL_BASE), read_u64(CONTROL_BASE + 8), read_u64(CONTROL_BASE + 16));
    let part = |at: u64, len: u64| match bytes.get(at as usize..at.saturating_add(len) as usize) {
        Some(b) => Image::open_tables(b),
        None => fault(),
    };
    let count = read_u64(CONTROL_SHARED);
    if count > MAX_SHARED as u64 {
        fault();
    }
    // SAFETY: `start` runs before any other thread, and alone touches `shared`.
    let shared = unsafe { &mut (*STATE.0.get()).shared };
    let mut opened = Ok(());
    for (k, slot) in shared.iter_mut().enumerate().take(count as usize) {
        let row = SHARED_TABLE + 16 * k as u64;
        match part(read_u64(row), read_u64(row + 8)) {
            Ok(image) => {
                slot.write(image);
            }
            Err(e) => {
                opened = Err(e);
                break;
            }
        }
    }
    let opened = opened.and_then(|()| {
        // SAFETY: the first `count` slots were written above, or `opened` is an error.
        let shared = unsafe { core::slice::from_raw_parts(shared.as_ptr().cast::<Image<'static>>(), count as usize) };
        let base = match base_len {
            0 => None,
            _ => Some(part(base_at, base_len)?),
        };
        match bytes.get(..own as usize) {
            Some(own) => Image::open_with(own, base.as_ref(), shared),
            None => fault(),
        }
    });
    let Ok(image) = opened else {
        fault();
    };
    if image.number_space() as usize > BITS_WORDS * 64 {
        fault();
    }
    let reads = ReadSet::distinct(&BITS, &MISSES);
    // The break's base, the pool and the warm reserve, from the host. The
    // hold time is 250 ms.
    let (heap_base, pool_blocks, reserve) = (read_u64(CONTROL + 24), read_u64(CONTROL + 32), read_u64(CONTROL + 40));
    let (loaded, tables) = (read_u64(CONTROL + 104), read_u64(CONTROL + 112));
    let (hold, reserve) = if compact_build() {
        (0, 0)
    } else {
        (frequency() / 4, reserve)
    };
    if tables == 0 || TABLES + tables * 0x1000 > TABLES_END {
        fault();
    }
    // This frame holds the sentry while it is made, the deepest the stack goes: it must stay in
    // the stack's 64 KiB, above the tables. The table of processes is a block of the
    // sentry's area for that, not a part of the sentry.
    let sp: u64;
    // SAFETY: reading the stack pointer has no effect.
    unsafe { asm!("mov {}, sp", out(reg) sp, options(nomem, nostack)) };
    if sp < TABLES_END {
        fault();
    }
    TABLES_USED.store(tables, Ordering::Relaxed);
    if pool().reset(pool_blocks as usize, loaded as usize, reserve, hold).is_none() {
        // The host loaded more blocks than the world may use.
        if loaded > pool_blocks {
            write_u64(CONTROL_MEMORY_OUT, 1);
        }
        fault();
    }
    // The table of processes, in a block of its own.
    if back_as(PROCESSES_VA, STACK_ATTRS).is_none() {
        fault_or_out_of_memory();
    }
    // Map the read-only, EL0-executable rt_sigreturn trampoline page in the shared SENTRY_AREA
    // level 1 entry so signal handlers return without executing from an NX stack.
    let Some(sig_e) = entry(SIGRETURN_VA, true) else {
        fault();
    };
    let sig_pa = core::ptr::addr_of!(SIGRETURN_PAGE) as u64;
    let sig_l3 = SIGRETURN_L3.0.get() as u64;
    let sig_attrs = PAGE_DESC | AF | SH_INNER | AP_EL0 | AP_RO | PROT_RO | PXN;
    write_entry(sig_l3, (sig_pa & ADDRESS) | sig_attrs);
    // SAFETY: publish the level 3 page entry before wiring the level 2 table descriptor.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    write_entry(sig_e as u64, (sig_l3 & ADDRESS) | TABLE_DESC);
    // SAFETY: publish the level 2 table descriptor before entering EL0.
    unsafe { asm!("dsb ishst", "isb", options(nostack)) };
    // A program the host loaded in the first block: the block becomes a slot with its guard pages.
    if let Some(e) = entry(0, false) {
        if read_entry(e as u64) & 0b11 == BLOCK_DESC && guard_first_block(e as u64).is_none() {
            fault();
        }
    }
    // The program's segments lie below the break, from the program memory's start.
    // A program the host loaded below the sentry's block has its break there too.
    let (floor, limit, other) = if heap_base < PROGRAM.0 {
        (PROGRAM_LOW.0, PROGRAM_LOW.1, PROGRAM)
    } else {
        (PROGRAM.0, PROGRAM.1, PROGRAM_LOW)
    };
    let Some(heap) = Heap::split(heap_base, limit, WINDOW.0, WINDOW.1)
        .and_then(|h| h.with_floor(floor))
        .and_then(|h| h.with_other_range(other))
        .and_then(|h| h.with_stack(STACK_START, STACK_END))
    else {
        fault();
    };
    let cpus = read_u64(CONTROL_CPUS).min(64) as u32;
    let caps = poet_vm_linux::caps::Caps { hwcap: read_u64(CONTROL_CAPS), hwcap2: read_u64(CONTROL_CAPS + 8) };
    // The layer, when the world writes one: the host made it empty with carboy, in
    // memory the program cannot reach, with the descriptors' paths after it.
    let layer_base = read_u64(CONTROL + 64);
    let mut layer = None;
    if layer_base != 0 {
        let (layer_len, budget, paths) = (
            read_u64(CONTROL + 72),
            read_u64(CONTROL + 80),
            read_u64(CONTROL + 88),
        );
        if layer_base != LAYER_BASE
            || layer_len == 0
            || paths < layer_base + layer_len
            || paths + LayerZone::PATHS_LEN as u64 > LAYER_BASE + LAYER_MAX
            || budget == 0
            || budget > u32::MAX as u64
        {
            fault();
        }
        // SAFETY: the host maps the layer and the paths at these addresses, for EL1 only, for the
        // whole run; nothing else in the guest refers to them.
        let (mem, pool) = unsafe {
            (
                core::slice::from_raw_parts_mut(layer_base as *mut u8, layer_len as usize),
                core::slice::from_raw_parts_mut(paths as *mut u8, LayerZone::PATHS_LEN),
            )
        };
        layer = Some(LayerZone {
            mem,
            budget: budget as u32,
            paths: pool,
        });
    }
    // The wall clock, from the host's time at the start of the run; in a deterministic world a
    // fixed date, and the run's own counter from 0.
    let deterministic = read_u64(CONTROL_DETERMINISTIC) == 1;
    DETERMINISTIC.store(deterministic, Ordering::Relaxed);
    RUN_TICKS.store(0, Ordering::Relaxed);
    TICKS_PER_US.store((frequency() / 1_000_000).max(1), Ordering::Relaxed);
    let clock = Clock {
        epoch_ns: read_u64(CONTROL_EPOCH) as i64,
        start: if deterministic { 0 } else { ticks() },
        frequency: frequency(),
    };
    let state = STATE.0.get();
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`); the table of processes is handed over once, here,
    // before any other thread runs. Its block is backed above, for EL1 alone, by the level 1 entry
    // every space shares, and nothing else lies in it. It is zeroes when first backed, which is
    // `Processes::NEW`, and the sentry alone touches it from here on.
    unsafe {
        let mem = GuestMemory { child_copy: None, image_len: len, stage: 0, spaces: first_space(), records: false, watches: false };
        let table = &mut *(PROCESSES_VA as *mut Processes);
        // Written into its place, and the layer given there, so the start's stack holds one
        // sentry while it is made.
        let sentry = (*state).sentry.write(Sentry::new(image, mem, reads, table).with_heap(heap).with_cpus(cpus).with_caps(caps).with_clock(clock).with_signal_word(&SIGNAL_SLOTS).with_alarm_word(&ALARM_TICKS).with_outside_word(outside_word()).with_read_only(read_only_list()));
        if let Some(zone) = layer {
            sentry.attach_layer(zone);
        }
        (*state).ready = true;
        (*state).frequency = frequency();
        (*state).start = ticks();
        (*state).ring_on = read_u64(ring::CONTROL_RING_ON) != 0;
        // The first program's standard streams and working folder, as the caller gave them.
        if let Some(sentry) = (*state).sentry() {
            // Enforce NX on the initially backed stack and loaded program blocks, then apply
            // exact ELF segment protections written by the host into SEGMENTS_TABLE.
            if sentry
                .memory_mut()
                .protect(STACK_START, STACK_END - STACK_START, prot::READ | prot::WRITE)
                .is_none()
            {
                fault();
            }
            if heap_base > floor
                && sentry
                    .memory_mut()
                    .protect(floor, heap_base - floor, prot::READ | prot::WRITE)
                    .is_none()
            {
                fault();
            }
            let seg_count = read_u64(SEGMENTS_TABLE);
            if seg_count > MAX_INITIAL_SEGMENTS as u64 {
                fault();
            }
            for i in 0..seg_count {
                let row = SEGMENTS_TABLE + 8 + i * 24;
                let vaddr = read_u64(row);
                let memsz = read_u64(row + 8);
                let seg_prot = read_u64(row + 16);
                if memsz == 0 {
                    continue;
                }
                let seg_start = vaddr / PAGE * PAGE;
                let Some(seg_end) = vaddr.checked_add(memsz).map(|e| e.div_ceil(PAGE) * PAGE)
                else {
                    fault();
                };
                sentry.register_segment(seg_start, seg_end, seg_prot);
                if sentry
                    .memory_mut()
                    .protect(seg_start, seg_end - seg_start, seg_prot)
                    .is_none()
                {
                    fault();
                }
            }
            // The host set SP_EL0 to the Linux entry stack, before any guest instruction.
            let sp: u64;
            asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack));
            sentry.initial_program_name(sp);
            let streams = read_u64(CONTROL_STREAMS);
            sentry.with_standard_links(
                streams as u8 & 7,
                (streams >> 8) as u8 & 7,
                (streams >> 16) as u8 & 7,
            );
            let (dir, dir_len) = (read_u64(CONTROL_DIR), read_u64(CONTROL_DIR + 8));
            if dir != 0 && dir_len != 0 {
                sentry.on_thread(0);
                sentry.at(clock_ticks());
                // The host found the folder in the image before the run started.
                if sentry.syscall(poet_vm_linux::nr::CHDIR, [dir, 0, 0, 0, 0, 0]) != Step::Return(0) {
                    fault();
                }
            }
        }
    }
}

/// The address spaces' tables at the start: the first space's alone.
const fn first_space() -> [u64; MAX_PROCS + 1] {
    let mut spaces = [0; MAX_PROCS + 1];
    spaces[0] = TABLES;
    spaces
}

/// Wakes what the call changed: a pipe's or a process's waiters, and a
/// thread that waits and was sent a signal.
fn wake_waiters(sentry: &mut Sentry<'static, GuestMemory>) {
    while let Some(w) = sentry.wake_due() {
        host_thread_call(1, [w.addr, u64::from(w.count), u64::from(w.bitset), 0]);
    }
    if sentry.signals_active() {
        while let Some(waiting) = sentry.interrupt_due() {
            host_thread_call(5, [u64::from(waiting), 0, 0, 0]);
        }
    }
}

/// Writes the result block for the host: the ticks and the read set's counts.
fn write_result(sentry: &Sentry<'static, GuestMemory>, start: u64, frequency: u64) {
    let reads = sentry.reads();
    write_u64(RESULT, MAGIC_RESULT);
    write_u64(RESULT + 8, start);
    write_u64(RESULT + 16, ticks());
    write_u64(RESULT + 24, frequency);
    write_u64(RESULT + 32, reads.numbers().count() as u64);
    write_u64(RESULT + 40, reads.miss_count() as u64);
    write_u64(RESULT + 48, reads.is_incomplete() as u64);
    write_u64(RESULT + 8 * counts::PEAK_WORD as u64, pool().peak_held() as u64);
    // The counts of a counts build follow the flag; the host reads them only when set.
    write_u64(RESULT + 8 * counts::FLAG_WORD as u64, counts::ENABLED as u64);
    if counts::ENABLED {
        #[cfg(feature = "counts")]
        {
            let peak = pool().peak_origins();
            counts::max(counts::POOL_PEAK_BLOCKS, peak.iter().copied().sum::<u32>() as u64);
            for (i, &blocks) in peak.iter().enumerate() {
                counts::add(counts::PEAK_ORIGINS + i, u64::from(blocks));
            }
        }
        for i in 0..counts::COUNTERS.len() {
            write_u64(RESULT + 8 * (counts::FIRST_WORD + i) as u64, counts::read(i));
        }
    }
}

/// Answers one system call. `frame` is the vectors' saved registers: x0 to x5 and x8 are the
/// call, and the answer goes in x0. Gives 0 when answered here, 1 when the host must answer, and
/// 2 after an `execve`, when the vectors restore every register from the frame.
#[unsafe(no_mangle)]
extern "C" fn sentry_svc(frame: *mut u64, irq: u64) -> u64 {
    // SAFETY: the vectors pass the frame they saved on this thread's stack, 32 words long.
    let f = unsafe { core::slice::from_raw_parts_mut(frame, FRAME_WORDS) };
    let args = [f[0], f[1], f[2], f[3], f[4], f[5]];
    let slot = slot();
    // x8 in an interrupted computation is arbitrary. Never dispatch or restart it as a call.
    let mut forced: Option<Step> = None;
    // Count each user call once, before signal return and any pipe retries.
    #[cfg(feature = "counts")]
    if irq == 0 {
        counts::add(counts::SVC, 1);
        let index = match f[8] {
            nr::CLOCK_GETTIME => 1,
            nr::GETTIMEOFDAY => 2,
            nr::GETTID => 3,
            nr::GETPID => 4,
            nr::GETPPID => 5,
            _ => 0,
        };
        if index != 0 {
            counts::add(counts::SVC + index, 1);
        }
    }
    if irq != 0 {
        if !signal_due(slot) {
            return 2;
        }
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
            fault();
        };
        note_space();
        sentry.on_thread(slot);
        forced = deliver_signal(sentry, f, u64::MAX, 0);
        if forced.is_none() {
            return 2;
        }
    } else if f[8] == nr::RT_SIGRETURN {
        return sigreturn(f, slot);
    }
    // A call that waits for a pipe is made again after the host's wait.
    loop {
    // The `TTBR0_EL1` a forked child starts with, found under the lock.
    let mut child_space = 0u64;
    let mut child_copy = None;
    // What the host carries out after the lock is let go: a thread to start, a wait, a sleep.
    let later = {
        let _guard = lock();
        #[cfg(feature = "counts")]
        if irq == 0 && matches!(f[8], nr::CLOCK_GETTIME | nr::GETTIMEOFDAY) {
            if let Some(guard) = &_guard {
                counts::add(counts::CLOCK_LOCKS, 1);
                counts::add(counts::CLOCK_WAIT_TICKS, guard.wait);
            }
        }
        let state = STATE.0.get();
        // SAFETY: under the lock (see `Cell`).
        let state = unsafe { &mut *state };
        let (start, frequency) = (state.start, state.frequency);
        let Some(sentry) = state.sentry() else {
            fault();
        };
        let space = note_space();
        sentry.on_thread(slot);
        // A thread of a process that ended ends without its call being answered; the
        // process's last thread frees its slot once the host has stopped it.
        let mut step = if forced.is_some() {
            forced.take().unwrap_or(Step::Return(0))
        } else if sentry.thread_ending(slot) {
            Step::ExitThread(ThreadExit { status: 0, clear_tid: 0 })
        } else {
            sentry.at(clock_ticks());
            #[cfg(feature = "counts")]
            DISPATCH.store(f[8], Ordering::Relaxed);
            let answer = sentry.syscall(f[8], args);
            #[cfg(feature = "counts")]
            DISPATCH.store(u64::MAX, Ordering::Relaxed);
            answer
        };
        // The layer asks for a spill: the host writes those pages to the layer's file
        // and maps them back, and the same call is made again, which nothing has changed yet.
        while let Step::Spill { first, count } = step {
            spill(first, count);
            step = sentry.syscall(f[8], args);
        }
        wake_waiters(sentry);
        // A signal due to this thread is delivered as the call returns: a handler's frame, or the
        // end of the process.
        if let Step::Return(value) = step {
            f[0] = value as u64;
            if sentry.signals_active() && sentry.signal_due() {
                if let Some(fatal) = deliver_signal(sentry, f, f[8], args[0]) {
                    step = fatal;
                }
            }
        }
        // A process's first thread runs on its parent's stack when it is given none.
        if let Step::Start(t) = &mut step {
            if (t.vfork || t.space.is_some()) && t.stack == 0 {
                let sp: u64;
                // SAFETY: reading SP_EL0, the program's stack pointer, has no effect.
                unsafe { asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack)) };
                t.stack = sp;
            }
        }
        match step {
            Step::Start(t) if back_as(stack_base(t.slot), STACK_ATTRS).is_none() => {
                if let Some(copy) = sentry.memory_mut().child_copy.take() {
                    copy.abandon();
                }
                // No pool block for the thread's sentry stack: the slot is free again.
                sentry.thread_failed(t.slot);
                count_threads(sentry);
                f[0] = (-errno::EAGAIN) as u64;
                return 0;
            }
            Step::Return(_) => {}
            _ => count_threads(sentry),
        }
        match step {
            Step::Return(_) => {
                // Memory the call freed may be due to go back to the host: one call each.
                while let Some(release) = sentry.release_due() {
                    give_back(release);
                }
                return 0;
            }
            // The thread's own sentry stack was backed above, a pool block only EL1 reaches, kept
            // for the slot; the parent's registers are copied for the host.
            Step::Start(t) => {
                // Until the host runs it, a stop of its process leaves its slot taken.
                sentry.thread_starting(t.slot);
                if let Some(id) = t.space {
                    child_space = sentry.memory().ttbr_of(id);
                    child_copy = sentry.memory_mut().child_copy.take();
                }
                let copy = (CLONE_FRAMES + u64::from(t.slot) * (FRAME_WORDS as u64 * 8)) as *mut u64;
                // SAFETY: the slot's frame lies in the sentry's block, below the tables.
                unsafe { core::ptr::copy_nonoverlapping(f.as_ptr(), copy, FRAME_WORDS) };
                step
            }
            Step::Spill { .. } | Step::ExecFailed => fault(),
            // A new program: the world has one thread, so nothing else runs meanwhile.
            Step::Exec(start) => {
                exec_start(f, start);
                return 2;
            }
            Step::Forward { nr: call, args: fwd } => {
                // The vectors forward the frame as it is, so a call the sentry changed on the way
                // (`read` of `/dev/urandom` is `getrandom`, a write to a duplicate of descriptor 1
                // is a write to 1) must be written into it.
                f[8] = call;
                f[..6].copy_from_slice(&fwd);
                if call == nr::EXIT_GROUP {
                    // The last thread's `exit` ends the world as `exit_group`: the
                    // vectors forward the frame, so it names the call the host must see.
                    f[8] = call;
                    f[0] = fwd[0];
                    write_result(sentry, start, frequency);
                    return 1;
                }
                // A write to descriptor 1 or 2 goes through the ring when the host turned it on
                //. The host checks the request again; the sentry only chooses the route.
                // The ring's thread reads the program's memory through the first space's tables, so
                // a process in a space of its own writes through the host.
                if state.ring_on && space & ADDRESS == TABLES && call == ring::WRITE && (fwd[0] == 1 || fwd[0] == 2) && fwd[2] <= ring::MAX_WRITE && fwd[1] >= PROGRAM.0 {
                    if let Some(result) = ring_write(&mut state.ring_seq, fwd) {
                        f[0] = result;
                        return 0;
                    }
                }
                return 1;
            }
            other => other,
        }
    };
    if let (Step::Start(t), Some(copy)) = (&later, child_copy) {
        copy.finish(t.slot, child_space);
    }
    // A wait that the world's next timer cuts short is asked again, and the call then finds the
    // timer's signal.
    if let Step::Block(w) = later {
        host_wait(w.addr, w.value, w.bitset, alarm_capped(w.timeout_ns).0);
        continue;
    }
    // A wait that involves links waits on the host's streams too, then the call is asked again.
    if let Step::BlockLinks { wait, read, write } = later {
        let limit = alarm_capped(wait.timeout_ns).0;
        let answer = host_link_call(poet_vm_linux::link::op::WAIT, [read, write, wait.addr, u64::from(wait.value), limit.unwrap_or(u64::MAX)]);
        if let Some(ns) = limit.filter(|_| answer as i64 == -errno::ETIMEDOUT) {
            pass_time(ns);
        }
        continue;
    }
    if let Step::ExitProcess(e) = later {
        // The process's other threads are stopped by the host, then their slots are free; this
        // thread ends last.
        if e.stop != 0 {
            host_thread_call(4, [e.stop, 0, 0, 0]);
            free_slots(slot, e.stop);
        }
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    // Other processes ended by a signal: their threads stop, then their slots are free.
    if let Step::Stop(mask) = later {
        host_thread_call(4, [mask, 0, 0, 0]);
        free_slots(slot, mask);
        f[0] = 0;
        return 0;
    }
    f[0] = match later {
        Step::Start(t) => match start_thread(t, child_space) {
            0 => {
                thread_started(t.slot);
                // The parent of a new process asks its call again, and waits for the child to let go.
                if t.vfork {
                    continue;
                }
                t.tid as u64
            }
            refused => {
                let _guard = lock();
                // SAFETY: under the lock (see `Cell`).
                if let Some(sentry) = unsafe { (*STATE.0.get()).sentry() } {
                    sentry.thread_failed(t.slot);
                    wake_waiters(sentry);
                    count_threads(sentry);
                }
                refused
            }
        },
        // A wait that a signal ended with none due is a wake the program may see.
        Step::Wait(w) => futex_wait(slot, w),
        Step::Wake(w) => host_thread_call(1, [w.addr, u64::from(w.count), u64::from(w.bitset), 0]),
        Step::Sleep(ns) => sleep(slot, ns),
        Step::ExitThread(e) => {
            host_thread_call(3, [e.status as u64, e.clear_tid, 0, 0]);
            // The host never runs an ended thread again.
            fault();
        }
        _ => fault(),
    };
    // A signal due as a wait ends, or a call that went to the host and back, is delivered here;
    // one that ends the process is carried out by the loop's next turn.
    if signal_due(slot) {
        let _guard = lock();
        let state = STATE.0.get();
        // SAFETY: under the lock (see `Cell`).
        if let Some(sentry) = unsafe { (*state).sentry() } {
            note_space();
            sentry.on_thread(slot);
            if let Some(fatal) = deliver_signal(sentry, f, f[8], args[0]) {
                forced = Some(fatal);
                continue;
            }
        }
    }
    return 0;
    }
}

/// The host runs the new thread in `new`. When its process ended while it started, the host
/// stops it now; whoever ended the process frees its slot.
#[inline(never)]
fn thread_started(new: u32) {
    let stop = {
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        match unsafe { (*STATE.0.get()).sentry() } {
            // Keep the reservation until the host has finished stopping
            // this occupant. A concurrent free_slots otherwise permits reuse.
            Some(sentry) if sentry.thread_ending(new) => 1 << new,
            Some(sentry) => sentry.thread_started(new),
            None => 0,
        }
    };
    if stop != 0 {
        host_thread_call(4, [stop, 0, 0, 0]);
        let _guard = lock();
        // SAFETY: under the lock (see `Cell`).
        if let Some(sentry) = unsafe { (*STATE.0.get()).sentry() } {
            sentry.thread_started(new);
        }
    }
}

/// The threads in `mask`, which the host has stopped, have their slots freed. A thread the host
/// is still starting is waited for, and stopped by whoever started it.
#[inline(never)]
fn free_slots(slot: u32, mask: u64) {
    let mut left = mask;
    while left != 0 {
        {
            let _guard = lock();
            // SAFETY: under the lock (see `Cell`).
            let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
                return;
            };
            // Other threads ran while the lock was let go: this call's space and process are the
            // ones to end the others in.
            note_space();
            sentry.on_thread(slot);
            left = sentry.free_slots(left);
            wake_waiters(sentry);
            count_threads(sentry);
        }
        if left != 0 {
            host_thread_call(2, [50_000, 0, 0, 0]);
        }
    }
}

/// Whether a signal is due for the thread in `slot`.
#[inline(never)]
fn signal_due(slot: u32) -> bool {
    // No signal was sent to the thread, none from outside the world, and its mask did not change:
    // nothing is due.
    if SIGNAL_SLOTS.load(Ordering::Acquire) & (1 << slot) == 0 && outside_word().load(Ordering::Acquire) == 0 {
        return false;
    }
    let _guard = lock();
    counts::add(counts::SIGNAL_CHECKS, 1);
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        return false;
    };
    sentry.on_thread(slot);
    // A signal from outside goes to the foreground group, and cuts short its other waits.
    sentry.take_outside();
    wake_waiters(sentry);
    sentry.signal_due()
}

/// A sleep of `ns` nanoseconds on the host, which goes on for what is left when a signal's wake
/// found none due. Gives the host's answer.
#[inline(never)]
fn sleep(slot: u32, ns: u64) -> u64 {
    let (start, frequency) = (ticks(), frequency().max(1));
    let mut left = ns;
    loop {
        let (asked, cut) = match alarm_capped(Some(left)) {
            (Some(asked), cut) => (asked, cut),
            (None, _) => (left, false),
        };
        let answer = host_thread_call(2, [asked, 0, 0, 0]);
        if answer == 0 {
            pass_time(asked);
            // The world's next timer, not the sleep, ended it: the sleep goes on unless its signal
            // is due.
            if !cut {
                return 0;
            }
            if alarm_rang(slot) {
                return (-errno::EINTR) as u64;
            }
        } else if answer as i64 != -errno::EINTR || signal_due(slot) {
            return answer;
        }
        // A deterministic world's sleep spent only what it asked for; one cut short by a signal
        // spent none.
        if DETERMINISTIC.load(Ordering::Relaxed) {
            if answer == 0 {
                left -= asked;
            }
        } else {
            let spent = (u128::from(ticks().wrapping_sub(start)) * 1_000_000_000 / u128::from(frequency)) as u64;
            left = ns.saturating_sub(spent);
        }
        if left == 0 {
            return 0;
        }
    }
}

/// A futex wait of the program on the host. A wait a signal ended with none due is a wake the
/// program may see; one the world's next timer ended goes on, for what is left of its own limit,
/// unless the timer's signal is due.
#[inline(never)]
fn futex_wait(slot: u32, w: poet_vm_linux::Wait) -> u64 {
    let start = now_ticks();
    loop {
        let left = w.timeout_ns.map(|limit| limit.saturating_sub(ns_of(now_ticks().wrapping_sub(start))));
        let (limit, cut) = alarm_capped(left);
        match host_wait(w.addr, w.value, w.bitset, limit) {
            r if cut && r as i64 == -errno::ETIMEDOUT => {
                if alarm_rang(slot) {
                    return (-errno::EINTR) as u64;
                }
            }
            r if r as i64 == -errno::EINTR && !signal_due(slot) => return 0,
            r => return r,
        }
    }
}

/// The counter now, as the world's clocks read it, without moving a deterministic world's on.
fn now_ticks() -> u64 {
    if DETERMINISTIC.load(Ordering::Relaxed) {
        RUN_TICKS.load(Ordering::Relaxed)
    } else {
        ticks()
    }
}

/// `ticks` of the counter in nanoseconds, rounded up.
fn ns_of(ticks: u64) -> u64 {
    (u128::from(ticks) * 1_000_000_000).div_ceil(u128::from(frequency().max(1))).min(u128::from(u64::MAX - 1)) as u64
}

/// A wait's time limit, cut to the world's next timer: the limit, and whether the timer cut it.
/// One load when no process has a timer.
#[inline]
fn alarm_capped(limit: Option<u64>) -> (Option<u64>, bool) {
    let at = ALARM_TICKS.load(Ordering::Acquire);
    if at == u64::MAX {
        return (limit, false);
    }
    let left = ns_of(at.saturating_sub(now_ticks()));
    match limit {
        Some(own) if own <= left => (Some(own), false),
        _ => (Some(left), true),
    }
}

/// The world's next timer ended a wait: fires what is due, cuts short the waits its signals reach,
/// and gives whether a signal is now due for the thread in `slot`.
#[inline(never)]
fn alarm_rang(slot: u32) -> bool {
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        return false;
    };
    // The thread is in the sentry, not waiting, so its own signal does not cut its next wait
    // short; it waits again, as a thread a signal reaches, when none is due.
    sentry.on_thread(slot);
    sentry.at(clock_ticks());
    sentry.fire_alarms();
    wake_waiters(sentry);
    let due = sentry.signal_due();
    if !due {
        sentry.waits_again();
    }
    due
}

/// The registers of the program, from the frame the vectors saved and the system registers.
#[inline(never)]
fn read_regs(f: &[u64]) -> Regs {
    let (sp, pc, pstate): (u64, u64, u64);
    // SAFETY: reading the program's SP_EL0, ELR_EL1 and SPSR_EL1 has no effect.
    unsafe {
        asm!("mrs {}, sp_el0", out(reg) sp, options(nomem, nostack));
        asm!("mrs {}, elr_el1", out(reg) pc, options(nomem, nostack));
        asm!("mrs {}, spsr_el1", out(reg) pstate, options(nomem, nostack));
    }
    let mut x = [0u64; 31];
    x.copy_from_slice(&f[..31]);
    Regs { x, sp, pc, pstate }
}

/// Puts `regs` where the vectors' `eret` takes them from: the frame and the system registers.
#[inline(never)]
fn write_regs(f: &mut [u64], regs: &Regs) {
    f[..31].copy_from_slice(&regs.x);
    // SAFETY: the registers of the program this vCPU runs, which the `eret` that follows reads;
    // nothing in the sentry uses them.
    unsafe {
        asm!("msr sp_el0, {}", in(reg) regs.sp, options(nomem, nostack));
        asm!("msr elr_el1, {}", in(reg) regs.pc, options(nomem, nostack));
        asm!("msr spsr_el1, {}", in(reg) regs.pstate, options(nomem, nostack));
    }
}

/// Delivers the signal due after a call that answered `f[0]`: a handler's frame is
/// written and the registers become its entry, and `None` is given; a signal whose action ends
/// the process gives the step that does it.
#[inline(never)]
fn deliver_signal(sentry: &mut Sentry<'static, GuestMemory>, f: &mut [u64], call: u64, first: u64) -> Option<Step> {
    let mut regs = read_regs(f);
    match sentry.deliver(&mut regs, call, first) {
        Delivery::None => None,
        Delivery::Handled => {
            save_vectors(sentry, regs.sp);
            write_regs(f, &regs);
            None
        }
        Delivery::Fatal(step) => Some(step),
    }
}

// The sentry uses the soft-float ABI. Only these instructions touch the interrupted SIMD state.
fn save_vectors(sentry: &mut Sentry<'static, GuestMemory>, frame: u64) {
    use poet_vm_linux::signal::{FPSIMD_OFFSET, FPSIMD_SIZE};
    let Some(area) = sentry.memory_mut().bytes_mut(frame + FPSIMD_OFFSET as u64, FPSIMD_SIZE) else {
        fault();
    };
    // SAFETY: the aligned handler frame was just written, and the stores fit its vector record.
    unsafe {
        asm!(
            ".arch_extension simd",
            "mrs x1, fpsr",
            "mrs x2, fpcr",
            "stp w1, w2, [x0, #8]",
            "stp q0, q1, [x0, #16]",
            "stp q2, q3, [x0, #48]",
            "stp q4, q5, [x0, #80]",
            "stp q6, q7, [x0, #112]",
            "stp q8, q9, [x0, #144]",
            "stp q10, q11, [x0, #176]",
            "stp q12, q13, [x0, #208]",
            "stp q14, q15, [x0, #240]",
            "stp q16, q17, [x0, #272]",
            "stp q18, q19, [x0, #304]",
            "stp q20, q21, [x0, #336]",
            "stp q22, q23, [x0, #368]",
            "stp q24, q25, [x0, #400]",
            "stp q26, q27, [x0, #432]",
            "stp q28, q29, [x0, #464]",
            "stp q30, q31, [x0, #496]",
            in("x0") area.as_mut_ptr(), out("x1") _, out("x2") _, options(nostack)
        );
    }
}

fn restore_vectors(sentry: &Sentry<'static, GuestMemory>, frame: u64) {
    use poet_vm_linux::signal::{FPSIMD_OFFSET, FPSIMD_SIZE};
    let Some(area) = sentry.memory().bytes(frame + FPSIMD_OFFSET as u64, FPSIMD_SIZE) else {
        fault();
    };
    // SAFETY: sigreturn validated the whole frame. The sentry uses no vector registers.
    unsafe {
        asm!(
            ".arch_extension simd",
            "ldp w1, w2, [x0, #8]",
            "msr fpsr, x1",
            "msr fpcr, x2",
            "ldp q0, q1, [x0, #16]",
            "ldp q2, q3, [x0, #48]",
            "ldp q4, q5, [x0, #80]",
            "ldp q6, q7, [x0, #112]",
            "ldp q8, q9, [x0, #144]",
            "ldp q10, q11, [x0, #176]",
            "ldp q12, q13, [x0, #208]",
            "ldp q14, q15, [x0, #240]",
            "ldp q16, q17, [x0, #272]",
            "ldp q18, q19, [x0, #304]",
            "ldp q20, q21, [x0, #336]",
            "ldp q22, q23, [x0, #368]",
            "ldp q24, q25, [x0, #400]",
            "ldp q26, q27, [x0, #432]",
            "ldp q28, q29, [x0, #464]",
            "ldp q30, q31, [x0, #496]",
            in("x0") area.as_ptr(), out("x1") _, out("x2") _, options(nostack)
        );
    }
}

/// `rt_sigreturn`: every register comes back from the frame at the stack pointer, and the vectors
/// restore them all (answer 2). A stack with no frame ends the world, as Linux ends the process.
#[inline(never)]
fn sigreturn(f: &mut [u64], slot: u32) -> u64 {
    let _guard = lock();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*STATE.0.get()).sentry() }) else {
        fault();
    };
    note_space();
    sentry.on_thread(slot);
    let mut regs = read_regs(f);
    let frame = regs.sp;
    if !sentry.sigreturn(&mut regs) {
        fault();
    }
    restore_vectors(sentry, frame);
    write_regs(f, &regs);
    2
}

/// Starts the program `execve` loaded: its 16 random bytes from the host, then
/// Linux's registers. Every general register is zero in the frame, and the caller's answer 2 has
/// the vectors restore all 31 of them; the SIMD registers, `FPCR`, `FPSR` and `TPIDR_EL0` are
/// zeroed here, and the program resumes at its entry with its stack.
fn exec_start(f: &mut [u64], start: ExecStart) {
    let answer: u64;
    // SAFETY: the forwarded `getrandom`, which the host answers by writing the program's memory
    // at `random_at`, the stack the sentry just wrote and backed.
    unsafe {
        asm!(
            "hvc #0",
            inout("x0") start.random_at => answer,
            in("x1") 16u64,
            in("x2") 0u64,
            in("x8") nr::GETRANDOM,
            options(nostack),
        );
    }
    if answer != 16 {
        fault();
    }
    f[..31].fill(0);
    // SAFETY: the registers of the program this vCPU runs, which the `eret` that follows the
    // call's return reads; nothing in the sentry uses them. EL0t, with interrupts masked, as the
    // host starts a program. The SIMD registers are cleared through their encodings (`movi vN.2d,
    // #0`), as the sentry is built without SIMD; CPACR_EL1 lets EL1 run them.
    unsafe {
        asm!(
            "msr elr_el1, {entry}",
            "msr sp_el0, {sp}",
            "msr tpidr_el0, xzr",
            "msr spsr_el1, {spsr}",
            "msr s3_3_c4_c4_0, xzr", // FPCR
            "msr s3_3_c4_c4_1, xzr", // FPSR
            ".inst 0x6f00e400", ".inst 0x6f00e401", ".inst 0x6f00e402", ".inst 0x6f00e403",
            ".inst 0x6f00e404", ".inst 0x6f00e405", ".inst 0x6f00e406", ".inst 0x6f00e407",
            ".inst 0x6f00e408", ".inst 0x6f00e409", ".inst 0x6f00e40a", ".inst 0x6f00e40b",
            ".inst 0x6f00e40c", ".inst 0x6f00e40d", ".inst 0x6f00e40e", ".inst 0x6f00e40f",
            ".inst 0x6f00e410", ".inst 0x6f00e411", ".inst 0x6f00e412", ".inst 0x6f00e413",
            ".inst 0x6f00e414", ".inst 0x6f00e415", ".inst 0x6f00e416", ".inst 0x6f00e417",
            ".inst 0x6f00e418", ".inst 0x6f00e419", ".inst 0x6f00e41a", ".inst 0x6f00e41b",
            ".inst 0x6f00e41c", ".inst 0x6f00e41d", ".inst 0x6f00e41e", ".inst 0x6f00e41f",
            entry = in(reg) start.entry,
            sp = in(reg) start.sp,
            spsr = in(reg) 0x340u64,
            options(nostack),
        );
    }
}

/// The base of the sentry's stack for the thread in `slot`, 1 and up: a 2 MiB block at
/// `slot` blocks into the sentry's area. The first thread's is in the block.
fn stack_base(slot: u32) -> u64 {
    SENTRY_AREA + u64::from(slot) * BLOCK
}

/// Asks the host to start the thread `t` on a vCPU of its own: `hvc #5`, with its slot, stack
/// and thread pointer, and `space`, the `TTBR0_EL1` of a forked child (0: the caller's). The frame to copy is at the slot's place. The host answers 0, or a negative errno.
fn start_thread(t: NewThread, space: u64) -> u64 {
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

/// A call about this thread the host carries out, without the lock: `hvc #6`, with `kind` (0 a
/// futex wait, 1 a futex wake, 2 a sleep, 3 the thread's end) and its words.
/// The host's link call (ADR nz4h): `op` of `poet_vm_linux::link::op`, with five words. The host
/// answers at once, never waiting, except for `WAIT`.
fn host_link_call(op: u64, words: [u64; 5]) -> u64 {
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

fn host_thread_call(kind: u64, words: [u64; 4]) -> u64 {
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
fn ring_write(seq: &mut u64, fwd: [u64; 6]) -> Option<u64> {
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
fn sync_code_range(addr: u64, len: usize) {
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
/// written byte by byte. The range lies in the program's memory or in the physmap, checked by the caller.
fn zero_blocks(addr: u64, len: usize) {
    let dczid: u64;
    // SAFETY: reading DCZID_EL0 has no effect.
    unsafe { asm!("mrs {}, dczid_el0", out(reg) dczid, options(nomem, nostack)) };
    // Bit 4 set: `dc zva` is prohibited; then only the bytes are written.
    let block = if dczid & (1 << 4) == 0 { 4usize << (dczid & 0xf) } else { 0 };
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

fn compact_build() -> bool {
    read_u64(CONTROL_COMPACT) == 1
}

/// Return an unused block under the allocation lock. Only the host can
/// confirm that a fresh anonymous mapping replaced the original pages.
fn give_back(release: Release) {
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

/// Delivers a synchronous `SIGSEGV` for an unhandled memory abort when the process installed a
/// handler; returns `2` so the vectors restore the full register frame into the handler, or `1`
/// to terminate the world with `GuestFault`.
#[inline(never)]
fn deliver_fault(
    sentry: &mut Sentry<'static, GuestMemory>,
    f: &mut [u64],
    far: u64,
    accerr: bool,
) -> u64 {
    let mut regs = read_regs(f);
    if sentry.deliver_sigsegv(&mut regs, far, accerr) {
        save_vectors(sentry, regs.sp);
        write_regs(f, &regs);
        2
    } else {
        1
    }
}

/// Called by the vectors for an abort from the program: a translation fault on an
/// address the program has mapped is backed, and a write to a block a `fork` shares is given a
/// block of its own or the block alone; the program goes on (0). A memory fault with a caught
/// `SIGSEGV` handler enters that handler (2). Anything else is the program's fault, which ends
/// the run (1).
#[unsafe(no_mangle)]
extern "C" fn sentry_abort(esr: u64, far: u64, frame: *mut u64) -> u64 {
    let ec = esr >> 26;
    let is_exec = ec == 0x20;
    let is_data = ec == 0x24;
    if !(is_data || is_exec) {
        return 1;
    }
    // SAFETY: `frame` is the 32-word register frame saved on the sentry's stack by `vectors.S`.
    let f = unsafe { core::slice::from_raw_parts_mut(frame, 32) };
    let is_write = is_data && esr & (1 << 6) != 0;
    let dfsc_class = (esr & 0x3f) >> 2;
    let translation = dfsc_class == 1;
    // A permission fault of any level, from a data access that writes (WnR).
    let shared_write = is_write && dfsc_class == 3;
    let guard = lock();
    let state = STATE.0.get();
    // SAFETY: under the lock (see `Cell`).
    let Some(sentry) = (unsafe { (*state).sentry() }) else {
        return 1;
    };
    // The memory is the faulting thread's process's, in its space.
    note_space();
    let slot = slot();
    if sentry.thread_ending(slot) {
        drop(guard);
        host_thread_call(3, [0, 0, 0, 0]);
        fault();
    }
    sentry.on_thread(slot);
    if !(translation || shared_write) {
        return deliver_fault(sentry, f, far, dfsc_class == 3);
    }
    let Some(prot_bits) = sentry.prot_at(far).map(u64::from) else {
        return deliver_fault(sentry, f, far, false);
    };
    if prot_bits == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    if is_exec && prot_bits & prot::EXEC == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    if is_write && prot_bits & prot::WRITE == 0 {
        return deliver_fault(sentry, f, far, true);
    }
    let t0 = counts::now();
    let done = if translation {
        let block_va = far / BLOCK * BLOCK;
        // Only while holding the lock, including the fallback through back_as.
        #[cfg(feature = "counts")]
        pool().set_context(sentry.fault_origin(far));
        let (attrs, backing) = if let Some(bp) = sentry.block_prot(block_va) {
            let bp = u64::from(bp);
            if bp & prot::WRITE == 0 {
                RO_LIVE.store(true, Ordering::Relaxed);
            }
            let attrs = block_attrs(bp);
            (attrs, back_fault_with(far, attrs))
        } else {
            let res = if let Some(e) = entry(block_va, true) {
                let desc = read_entry(e as u64);
                if desc & 0b11 == 0 {
                    if let Some(l3) = ensure_l3(block_va) {
                        let rw = prot::READ | prot::WRITE;
                        for i in 0..512u64 {
                            let va = block_va + i * PAGE;
                            let hint = match sentry.prot_at(va).map(u64::from) {
                                None | Some(0) => GUARD,
                                Some(p) if p == rw => 0,
                                Some(p) => {
                                    if p & prot::WRITE == 0 {
                                        RO_LIVE.store(true, Ordering::Relaxed);
                                    }
                                    PROT_HINT | prot_extra(p)
                                }
                            };
                            write_entry(l3 + i * 8, hint);
                        }
                        // SAFETY: publish L3 hints before filling the slot.
                        unsafe { asm!("dsb ishst", "isb", options(nostack)) };
                        back(far)
                    } else {
                        None
                    }
                } else if desc & 0b11 == BLOCK_DESC {
                    // Another thread or syscall already backed this slot as a 2 MiB block while
                    // we waited for the lock. Split it into L3 without discarding the live pool
                    // block, then enforce per-page protections in place.
                    if let Some(l3) = ensure_l3(block_va) {
                        let mut stale = [0u64; 8];
                        let mut sync_exec = false;
                        for i in 0..512u64 {
                            let va = block_va + i * PAGE;
                            let pe = l3 + i * 8;
                            let old = read_entry(pe);
                            let p = sentry.prot_at(va).map(u64::from).unwrap_or(0);
                            let new = if p == 0 {
                                (old & (ADDRESS | FILE | COW)) | GUARD
                            } else {
                                if p & prot::WRITE == 0 {
                                    RO_LIVE.store(true, Ordering::Relaxed);
                                }
                                let cow = old & COW;
                                let ro_cow = if cow != 0 { AP_RO | COW } else { 0 };
                                (old & ADDRESS) | page_attrs(p) | ro_cow
                            };
                            if new != old {
                                write_entry(pe, new);
                                if old & 0b11 == PAGE_DESC {
                                    stale[(i / 64) as usize] |= 1 << (i % 64);
                                }
                                if new & 0b11 == PAGE_DESC && new & UXN == 0 {
                                    sync_exec = true;
                                }
                            }
                        }
                        if stale.iter().any(|&w| w != 0) {
                            forget_pages(block_va, &stale);
                        } else {
                            // SAFETY: publish updated L3 entries to the walker.
                            unsafe { asm!("dsb ishst", "isb", options(nostack)) };
                        }
                        if sync_exec {
                            for i in 0..512u64 {
                                let pdesc = read_entry(l3 + i * 8);
                                if pdesc & 0b11 == PAGE_DESC && pdesc & UXN == 0 {
                                    sync_code_range(block_va + i * PAGE, PAGE as usize);
                                }
                            }
                        }
                        Some(())
                    } else {
                        None
                    }
                } else {
                    back(far)
                }
            } else {
                None
            };
            (PROGRAM_ATTRS, Backing::Done(res))
        };
        #[cfg(feature = "counts")]
        pool().set_context(Origin::Call);
        match backing {
            Backing::Done(done) => done,
            Backing::Zero(block) => {
                counts::add(counts::FAULTS, 1);
                counts::max(counts::POOL_PEAK_BLOCKS, pool().count_used() as u64);
                drop(guard);
                // The block is this vCPU's alone: no entry names it, and no other vCPU frees it.
                zero_block(block, true);
                return finish_fault(far, block, attrs);
            }
        }
    } else {
        match writable_fault(far) {
            Writing::Done(done) => done,
            Writing::Copy { source, copy, desc, seen } => {
                counts::add(counts::FAULTS, 1);
                counts::add(counts::BLOCK_COPIES_OUTSIDE, 1);
                drop(guard);
                // The copy is this vCPU's alone: no entry names it, and the source is pinned.
                copy_block(source, copy);
                return finish_copy(far, source, copy, desc, seen);
            }
        }
    };
    counts::add(counts::FAULTS, 1);
    counts::add(counts::FAULT_TICKS, counts::now().wrapping_sub(t0));
    counts::max(counts::POOL_PEAK_BLOCKS, pool().count_used() as u64);
    if done.is_none() {
        let pool = pool();
        if pool.count_used() >= pool.blocks() {
            write_u64(CONTROL_MEMORY_OUT, 1);
        }
        return 1;
    }
    0
}

/// Asks the host to spill data pages `first..first + count` of the layer: `hvc #4`.
/// The host answers 0 in x0 once they are in the file and recorded as spilled; anything else
/// ends the run.
fn spill(first: u32, count: u32) {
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

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    fault()
}
