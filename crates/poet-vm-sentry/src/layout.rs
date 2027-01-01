//! Guest physical/virtual address layout, control/result block offsets, and ARM64 page-table
//! descriptor constants shared across `poet-vm-sentry`.

use core::cell::UnsafeCell;
use core::sync::atomic::AtomicU64;

use poet_vm_image::DEFAULT_MISSES;
use poet_vm_linux::heap::prot;
use poet_vm_linux::{Heap, INOTIFY_AREA, MAX_PROCS, PIPES, PIPES_PER_BLOCK, Processes, WAIT_WORDS};

/// The program's loaded segments and its break.
pub(crate) const PROGRAM: (u64, u64) = (0x4020_0000, 0x8000_0000);
/// Where a program linked low goes, below the sentry's block: from 64 KiB, so a program linked at
/// 0x10000 starts, while the pages below stay unmapped and a null pointer faults.
pub(crate) const PROGRAM_LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
/// The sentry's own memory in the program's tables, which only EL1 reaches and every space shares:
/// the threads' stacks, a block a slot, and the pipes' block after them.
pub(crate) const SENTRY_AREA: u64 = 0x72_0000_0000;
/// The top of the program's stack, and of its address space.
pub(crate) const STACK_END: u64 = 0x70_0000_0000;
/// The bottom of the stack: 8 MiB, as `prlimit64` reports.
pub(crate) const STACK_START: u64 = STACK_END - (8 << 20);
/// The window of the program's mappings, above the image's range.
pub(crate) const WINDOW: (u64, u64) = (LAYER_BASE + LAYER_MAX, STACK_START - BLOCK);
/// A block of the program's address space and of the pool.
pub(crate) const BLOCK: u64 = 2 << 20;
/// Where the pool starts, in the guest's physical addresses.
pub(crate) const POOL_BASE: u64 = 0x8_0000_0000;
/// The page tables: level 1 first, then level 2 tables, each 4 KiB, from after the wait words to
/// the sentry's stack.
pub(crate) const TABLES: u64 = 0x4010_8000;
pub(crate) const TABLES_END: u64 = 0x401F_0000;
/// The dirty set the host reads after the world: one bit for each pool block handed out.
pub(crate) const DIRTY: u64 = 0x4010_1000;
/// The sparse set, after the dirty set: the pool blocks backed for the sentry's own memory, which
/// the host's clear zeroes only where a page holds bytes.
pub(crate) const SPARSE: u64 = DIRTY + poet_vm_linux::pool::MAX_BLOCKS as u64 / 8;
const _: () = assert!(SPARSE + poet_vm_linux::pool::MAX_BLOCKS as u64 / 8 <= CLONE_FRAMES);
/// Where the host maps the image, read-only.
pub(crate) const IMAGE_BASE: u64 = 0x1_0000_0000;
/// The most the image takes: 16 level 1 entries.
pub(crate) const IMAGE_MAX: u64 = 16 << 30;
/// Where the host maps a world's layer and the descriptors' paths, for EL1 only: from the image's
/// end.
pub(crate) const LAYER_BASE: u64 = IMAGE_BASE + IMAGE_MAX;
/// The most the layer and the paths take: 8 level 1 entries.
pub(crate) const LAYER_MAX: u64 = 8 << 30;
/// Where the frame of a thread's `clone` is copied for the host, 256 bytes a slot.
pub(crate) const CLONE_FRAMES: u64 = 0x4010_2000;
/// The frame: x0 to x30, 8 bytes each, and a word of padding.
pub(crate) const FRAME_WORDS: usize = 32;
/// The wait words, a word each, which the host reads for a wait: the pipes' change counters (ADR
/// 0033), the processes', the lock word and the poll word.
pub(crate) const WAIT_WORDS_AT: u64 = 0x4010_6000;
/// The initial ELF segments table the host writes before the run: count (`u64`), then up to 32
/// tuples of `(vaddr, memsz, prot)`.
pub(crate) const SEGMENTS_TABLE: u64 = 0x4010_7000;
pub(crate) const MAX_INITIAL_SEGMENTS: usize = 32;
/// The pipes' buffers: pool blocks only EL1 reaches, after the threads' stacks, each backed at
/// the first pipe of it.
pub(crate) const PIPES_VA: u64 = SENTRY_AREA + 64 * BLOCK;
/// The records of the address spaces (`Memory::space_records`): a block only EL1 reaches, after
/// the pipes' blocks, backed when a process first needs a space of its own.
pub(crate) const RECORDS_VA: u64 = PIPES_VA + PIPES.div_ceil(PIPES_PER_BLOCK) as u64 * BLOCK;
const _: () = assert!(MAX_PROCS * core::mem::size_of::<Heap>() <= BLOCK as usize);
/// inotify's watches and queues (`Memory::watch_area`): a block only EL1 reaches, after the
/// records, backed at the first `inotify_init1`.
pub(crate) const WATCHES_VA: u64 = RECORDS_VA + BLOCK;
const _: () = assert!(INOTIFY_AREA <= BLOCK as usize);
/// The table of the world's processes: a block only EL1 reaches, after
/// inotify's, backed when the sentry starts. A block the world has not used is zeroes, which is
/// `Processes::NEW`, and making the sentry writes PID 1's entry alone.
pub(crate) const PROCESSES_VA: u64 = WATCHES_VA + BLOCK;
const _: () = assert!(core::mem::size_of::<Processes>() <= BLOCK as usize);
/// Read-only, EL0-executable `rt_sigreturn` trampoline page in the shared `SENTRY_AREA` level 1
/// entry so signal handlers return cleanly while guest stacks remain non-executable (NX).
pub(crate) const SIGRETURN_VA: u64 = PROCESSES_VA + BLOCK;
const _: () = assert!(
    SIGRETURN_VA + BLOCK <= SENTRY_AREA + (1 << 30),
    "in the area's level 1 entry"
);

#[repr(C, align(4096))]
pub(crate) struct SigreturnPage {
    code: [u32; 2],
    _pad: [u32; 1022],
}

/// `mov x8, #139; svc #0` (`rt_sigreturn`), padded with zeroes to one 4 KiB page.
pub(crate) static SIGRETURN_PAGE: SigreturnPage = SigreturnPage {
    code: [0xd280_1168, 0xd400_0001],
    _pad: [0; 1022],
};

#[repr(C, align(4096))]
pub(crate) struct SigreturnTable(pub(crate) UnsafeCell<[u64; 512]>);
// SAFETY: written once during single-threaded `sentry_start` before EL0 runs.
unsafe impl Sync for SigreturnTable {}

pub(crate) static SIGRETURN_L3: SigreturnTable = SigreturnTable(UnsafeCell::new([0; 512]));
const _: () = assert!(
    WAIT_WORDS_AT + 4 * WAIT_WORDS as u64 <= SEGMENTS_TABLE
        && SEGMENTS_TABLE + 0x1000 <= TABLES
        && TABLES < TABLES_END
);

/// The control block the host writes: a magic, the image's address and its length.
pub(crate) const CONTROL: u64 = 0x4010_0000;
/// The result block the sentry writes at the end: the magic, the ticks and the read set.
pub(crate) const RESULT: u64 = 0x4010_0100;
/// Where each shared image lies in the image's range and its length, two words each.
pub(crate) const SHARED_TABLE: u64 = 0x4010_0600;
/// The paths that take no write, as `poet_vm_linux::read_only` writes them (ADR rncn).
pub(crate) const READ_ONLY: u64 = 0x4010_0800;
pub(crate) const MAGIC_CONTROL: u64 = 0x424a_4354_524c_0001;
pub(crate) const MAGIC_RESULT: u64 = 0x424a_5245_5355_4c54;
/// The host's wall clock at the run's start, in nanoseconds since the Unix epoch.
pub(crate) const CONTROL_EPOCH: u64 = CONTROL + 56;
/// The CPUs the host has, for `sched_getaffinity`.
pub(crate) const CONTROL_CPUS: u64 = CONTROL + 120;
/// `AT_HWCAP` and `AT_HWCAP2`, which the host works out from the vCPU's ID registers.
pub(crate) const CONTROL_CAPS: u64 = CONTROL + 128;
/// 1 when the world is deterministic (ADR h5d2), then the memory it is told of, in bytes.
pub(crate) const CONTROL_DETERMINISTIC: u64 = CONTROL + 144;
pub(crate) const CONTROL_RAM: u64 = CONTROL + 152;
/// 1 when the world has a boundary port of its caller's, so a `socket` makes a link (ADR nz4h).
pub(crate) const CONTROL_BOUNDARY: u64 = CONTROL + 168;
/// The standard streams the caller gave as links, a bit each, in the next byte those that are
/// sockets (ADR hf8d), and in the third those that are terminals (ADR hku3).
pub(crate) const CONTROL_STREAMS: u64 = CONTROL + 176;
/// The first program's working folder: its path's address and length, or zeroes (ADR hf8d).
pub(crate) const CONTROL_DIR: u64 = CONTROL + 184;
/// The signals the caller sends from outside the world, a bit each, which the host sets and the
/// sentry takes (ADR hku3).
pub(crate) const CONTROL_OUTSIDE: u64 = CONTROL + 200;
/// 1 once the world needed a block of memory and its pool had none left (ADR 2qux): the host
/// ends the run as out of memory.
pub(crate) const CONTROL_MEMORY_OUT: u64 = CONTROL + 208;
/// The image's own length, where its base starts in the image's range, and the base's length:
/// zeroes but the first for an image with no base (ADR kpw8).
pub(crate) const CONTROL_BASE: u64 = CONTROL + 216;
/// The number of the image's shared images; their places are at `SHARED_TABLE` (ADR kpw8).
pub(crate) const CONTROL_SHARED: u64 = CONTROL + 240;
/// Final control word, set only on new compact build layers.
pub(crate) const CONTROL_COMPACT: u64 = CONTROL + 248;

/// Bits for the read set: one for each entry of an image of up to 2^20 entries.
pub(crate) const BITS_WORDS: usize = 1 << 14;
pub(crate) static BITS: [AtomicU64; BITS_WORDS] = [const { AtomicU64::new(0) }; BITS_WORDS];
pub(crate) static MISSES: [AtomicU64; DEFAULT_MISSES] =
    [const { AtomicU64::new(0) }; DEFAULT_MISSES];

pub(crate) const TABLE_DESC: u64 = 0b11;
pub(crate) const BLOCK_DESC: u64 = 0b01;
pub(crate) const AF: u64 = 1 << 10;
pub(crate) const SH_INNER: u64 = 0b11 << 8;
pub(crate) const AP_EL0: u64 = 1 << 6;
pub(crate) const PXN: u64 = 1 << 53;
pub(crate) const UXN: u64 = 1 << 54;
/// Not global: the TLB keeps the entry for its address space's ASID alone.
pub(crate) const NG: u64 = 1 << 11;
/// The attributes of a block of the program's memory (non-executable by default), and of a
/// thread's sentry stack, which only the sentry reaches.
pub(crate) const PROGRAM_ATTRS: u64 = BLOCK_DESC | AF | SH_INNER | AP_EL0 | PXN | UXN | NG;
/// Where the pool is mapped for EL1 in every address space, with level 1 blocks.
pub(crate) const PHYSMAP: u64 = 0x78_0000_0000;
/// The level 1 index of the physmap's first GiB.
pub(crate) const PHYSMAP_L1: u64 = PHYSMAP >> 30;
/// The ASID's place in `TTBR0_EL1`.
pub(crate) const ASID_SHIFT: u64 = 48;
pub(crate) const STACK_ATTRS: u64 = BLOCK_DESC | AF | SH_INNER | PXN | UXN;
/// Read-only for EL0 and EL1 both (AP[2]).
pub(crate) const AP_RO: u64 = 1 << 7;
/// A software bit: the block is shared by a `fork` and copied when written.
pub(crate) const COW: u64 = 1 << 55;
pub(crate) const ADDRESS: u64 = 0x0000_ffff_ffff_f000;
/// A page of a level 3 table: its descriptor's low bits, as a table's at level 2.
pub(crate) const PAGE_DESC: u64 = 0b11;
/// A page of the guest, the granule of a level 3 table.
pub(crate) const PAGE: u64 = 0x1000;
/// The attributes of a page of the program's memory in a level 3 table (non-executable by default).
pub(crate) const PAGE_ATTRS: u64 = PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | UXN | NG;
/// A software bit: the page is the image's, read-only, and copied when written.
pub(crate) const FILE: u64 = 1 << 56;
/// A software bit: the page or block is intentionally read-only (`PROT_READ` / `.rodata` / `.text`).
pub(crate) const PROT_RO: u64 = 1 << 57;
/// The attributes of a page that names the image's.
pub(crate) const FILE_ATTRS: u64 = PAGE_ATTRS | AP_RO | FILE;
/// A software mark on an invalid page/block entry: a null guard below `PROGRAM_LOW` or `PROT_NONE`.
pub(crate) const GUARD: u64 = 1 << 58;
/// A software mark on an invalid page/block entry carrying explicit protection bits before backing.
pub(crate) const PROT_HINT: u64 = 1 << 59;
/// The pages at the address space's start that stay unmapped, in the first block's level 3 table.
pub(crate) const GUARD_PAGES: u64 = PROGRAM_LOW.0 / PAGE;
/// The most pool blocks a world cuts into level 3 tables: 32,768 tables.
pub(crate) const L3_BLOCKS: usize = 64;
/// The tables of a block.
pub(crate) const L3_PER_BLOCK: usize = (BLOCK / PAGE) as usize;
pub(crate) const TABLES_WORDS: usize = ((TABLES_END - TABLES) / 0x1000).div_ceil(64) as usize;

pub(crate) fn prot_extra(prot_bits: u64) -> u64 {
    let mut extra = 0u64;
    if prot_bits & prot::WRITE == 0 {
        extra |= AP_RO | PROT_RO;
    }
    if prot_bits & prot::EXEC == 0 {
        extra |= UXN;
    }
    extra
}

pub(crate) fn block_attrs(prot_bits: u64) -> u64 {
    (BLOCK_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | prot_extra(prot_bits)
}

pub(crate) fn page_attrs(prot_bits: u64) -> u64 {
    (PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | prot_extra(prot_bits)
}

/// The word of signals from outside, in the control block.
pub(crate) fn outside_word() -> &'static AtomicU64 {
    // SAFETY: the control block is mapped for the sentry's whole life, the word is aligned, and the
    // host and the sentry touch it only atomically.
    unsafe { &*(CONTROL_OUTSIDE as *const AtomicU64) }
}

/// The list of paths that take no write, which the host wrote before the run.
pub(crate) fn read_only_list() -> &'static [u8] {
    // SAFETY: the area is in the sentry's block, mapped for the sentry's whole life, which only
    // the host writes, and only before the run.
    unsafe { core::slice::from_raw_parts(READ_ONLY as *const u8, poet_vm_linux::read_only::MAX) }
}

pub(crate) fn read_u64(at: u64) -> u64 {
    // SAFETY: the control block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::read_volatile(at as *const u64) }
}

pub(crate) fn write_u64(at: u64, value: u64) {
    // SAFETY: the result block is mapped for the sentry at a fixed address.
    unsafe { core::ptr::write_volatile(at as *mut u64, value) }
}

pub(crate) fn compact_build() -> bool {
    read_u64(CONTROL_COMPACT) == 1
}

/// The base of the sentry's stack for the thread in `slot`, 1 and up: a 2 MiB block at
/// `slot` blocks into the sentry's area. The first thread's is in the block.
pub(crate) fn stack_base(slot: u32) -> u64 {
    SENTRY_AREA + u64::from(slot) * BLOCK
}

/// The address spaces' tables at the start: the first space's alone.
pub(crate) const fn first_space() -> [u64; MAX_PROCS + 1] {
    let mut spaces = [0; MAX_PROCS + 1];
    spaces[0] = TABLES;
    spaces
}
