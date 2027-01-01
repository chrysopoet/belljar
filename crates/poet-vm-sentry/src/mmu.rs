//! Level 1 / Level 2 stage-1 page-table management, 2 MiB block backing, dirty/sparse tracking,
//! and copy-on-write block ownership.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use poet_vm_linux::counts;
#[cfg(feature = "counts")]
use poet_vm_linux::nr;
use poet_vm_linux::pool::Origin;

use crate::l3::{
    L3_LIVE, back_pages, fill_slot, guard_first_block, make_page_writable, page_entry, physmap_of,
    table_of, unback_table,
};
use crate::layout::{
    ADDRESS, AF, AP_EL0, AP_RO, ASID_SHIFT, BLOCK, BLOCK_DESC, COW, DIRTY, GUARD, IMAGE_BASE,
    LAYER_BASE, LAYER_MAX, NG, PAGE, PAGE_DESC, PHYSMAP, PHYSMAP_L1, POOL_BASE, PROGRAM,
    PROGRAM_ATTRS, PROGRAM_LOW, PROT_HINT, PROT_RO, PXN, SENTRY_AREA, SH_INNER, SPARSE,
    STACK_ATTRS, STACK_END, TABLE_DESC, TABLES, TABLES_END, TABLES_WORDS, UXN, WINDOW,
};
#[cfg(feature = "counts")]
use crate::sync::DISPATCH;
use crate::sync::{FORKS, PINS, deferred, free_block, pool, slot, sync_code_range, zero_blocks};

/// The tables written so far: the host's, then the sentry's.
pub(crate) static TABLES_USED: AtomicU64 = AtomicU64::new(0);
/// The block last found backed, plus one (0: none): most calls touch the block the last one did,
/// so this spares them the walk of the tables. `unback` forgets it, and so does a call from
/// another address space (`LAST_SPACE`).
pub(crate) static LAST_BACKED: AtomicU64 = AtomicU64::new(0);
/// The `TTBR0_EL1` of the last call: `LAST_BACKED` is of its space, and `entry` walks its level 1
/// table.
pub(crate) static LAST_SPACE: AtomicU64 = AtomicU64::new(TABLES);
/// Whether a second address space was ever made: until then every call runs the first, and the
/// block remembered as backed needs no check of the space.
pub(crate) static SPACES_MADE: AtomicBool = AtomicBool::new(false);
/// Whether a `fork` ever shared a block: until then no block is read-only, and a write by the
/// sentry needs no check.
pub(crate) static COW_LIVE: AtomicBool = AtomicBool::new(false);
/// Whether any read-only (`PROT_RO`) page or block has been installed.
pub(crate) static RO_LIVE: AtomicBool = AtomicBool::new(false);
/// The tables given back, a bit each from `TABLES`, taken before new ones.
static TABLES_FREE: [AtomicU64; TABLES_WORDS] = [const { AtomicU64::new(0) }; TABLES_WORDS];

/// The calling vCPU's `TTBR0_EL1`: its address space's level 1 table, and its ASID.
pub(crate) fn ttbr0() -> u64 {
    let v: u64;
    // SAFETY: reading TTBR0_EL1 has no effect.
    unsafe { asm!("mrs {}, ttbr0_el1", out(reg) v, options(nomem, nostack)) };
    v
}

/// The calling vCPU's `TTBR0_EL1`, after forgetting the block remembered as backed when it is of
/// another space. Called under the lock.
pub(crate) fn note_space() -> u64 {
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
pub(crate) fn shared_l1(i: u64) -> bool {
    i == SENTRY_AREA >> 30
        || (IMAGE_BASE >> 30..(LAYER_BASE + LAYER_MAX) >> 30).contains(&i)
        || i >= PHYSMAP_L1
}

/// A zeroed table from the tables' range: one given back, or the next unused.
pub(crate) fn take_table() -> Option<u64> {
    let at = match TABLES_FREE
        .iter()
        .enumerate()
        .find(|(_, w)| w.load(Ordering::Relaxed) != 0)
    {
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
pub(crate) fn free_table(at: u64) {
    let i = (at - TABLES) / 0x1000;
    let word = &TABLES_FREE[(i / 64) as usize];
    word.store(
        word.load(Ordering::Relaxed) | 1 << (i % 64),
        Ordering::Relaxed,
    );
}

pub(crate) fn read_entry(at: u64) -> u64 {
    // SAFETY: callers pass an entry of a table in the sentry's block.
    unsafe { core::ptr::read_volatile(at as *const u64) }
}

pub(crate) fn write_entry(at: u64, value: u64) {
    // SAFETY: callers pass an entry of a table in the sentry's block.
    unsafe { core::ptr::write_volatile(at as *mut u64, value) }
}

/// Removes every TLB entry of `asid`, on every vCPU.
pub(crate) fn forget_asid(asid: u64) {
    // SAFETY: barriers and a TLB invalidation change no data.
    unsafe {
        asm!(
            "dsb ishst",
            "tlbi aside1is, {}",
            "dsb ish",
            "isb",
            in(reg) asid << ASID_SHIFT,
            options(nostack)
        );
    }
}

/// Whether `[addr, addr + len)` lies in the program's memory: its segments and break, its
/// mappings, or its stack.
pub(crate) fn in_program(addr: u64, len: u64) -> bool {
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
pub(crate) fn entry(va: u64, make: bool) -> Option<*mut u64> {
    let i = va >> 30;
    let base = if shared_l1(i) {
        TABLES
    } else {
        LAST_SPACE.load(Ordering::Relaxed) & ADDRESS
    };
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
pub(crate) fn backed(va: u64) -> bool {
    if LAST_BACKED.load(Ordering::Relaxed) == va / BLOCK * BLOCK + 1 {
        return true;
    }
    // SAFETY: the entry lies in a table of the sentry's block.
    entry(va, false).is_some_and(|e| unsafe { core::ptr::read_volatile(e) } & 0b11 == BLOCK_DESC)
}

/// Backs the block of `va` with a block of the pool, for the program, zeroed if it was used before.
/// `None` when the pool or the tables are full.
pub(crate) fn back(va: u64) -> Option<()> {
    back_as(va, PROGRAM_ATTRS)
}

/// Backs the block of `va` with `attrs`.
pub(crate) fn back_as(va: u64, attrs: u64) -> Option<()> {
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
pub(crate) fn zero_block(block: u64, outside: bool) {
    let t0 = counts::now();
    zero_blocks(PHYSMAP + block * BLOCK, BLOCK as usize);
    counts::add(counts::BLOCKS_ZEROED, 1);
    counts::add(counts::ZERO_TICKS, counts::now().wrapping_sub(t0));
    if outside {
        counts::add(counts::ZERO_OUTSIDE_BYTES, BLOCK);
    }
}

/// Writes the entry `e` of the slot at `block_va` to name pool block `block`, zeroed or fresh.
pub(crate) fn name_block(e: *mut u64, block: u64, attrs: u64, block_va: u64) {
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
pub(crate) enum Backing {
    /// Backed, or not (`None`: the pool or the tables are full).
    Done(Option<()>),
    /// A pool block used before was taken for the fault's slot, which nothing names yet: it is
    /// zeroed after the lock is let go, then named under the lock again.
    Zero(u64),
}

/// Backs the block of `va` for the program's translation fault with `attrs`, as `back_as` does,
/// except that a pool block used before is not zeroed under the lock when the caller holds it: it
/// is given back to the caller to zero while it is still the caller's alone.
pub(crate) fn back_fault_with(va: u64, attrs: u64) -> Backing {
    let block_va = va / BLOCK * BLOCK;
    if !deferred(slot()).holds
        || LAST_BACKED.load(Ordering::Relaxed) == block_va + 1
        || block_va == 0
    {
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

/// Takes the block of `va` back into the pool: its entry is cleared and its TLB entry removed.
pub(crate) fn unback(va: u64) {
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
pub(crate) fn mark_dirty(block: u64) {
    let dirty = (DIRTY + block / 64 * 8) as *mut u64;
    // SAFETY: the dirty set lies in the sentry's block.
    unsafe {
        core::ptr::write_volatile(dirty, core::ptr::read_volatile(dirty) | 1 << (block % 64));
    }
}

/// Records that pool block `block` is the sentry's own memory, for the host's clear.
pub(crate) fn mark_sparse(block: u64) {
    let sparse = (SPARSE + block / 64 * 8) as *mut u64;
    // SAFETY: the sparse set lies in the sentry's block.
    unsafe {
        core::ptr::write_volatile(sparse, core::ptr::read_volatile(sparse) | 1 << (block % 64));
    }
}

/// Makes the block of `va`, which is backed, one the calling space may write. A block
/// no `fork` shares is as it was. A shared block is read-only in each space that maps it: the
/// last space to write it takes it over, and any other gets a copy in a block of its own.
/// `None` when the block is not backed, or the pool has none left for the copy.
pub(crate) fn make_writable(va: u64) -> Option<()> {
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
        unsafe {
            asm!(
                "dsb ishst",
                "tlbi vaae1is, {}",
                "dsb ish",
                "isb",
                in(reg) va >> 12,
                options(nostack)
            );
        }
        return Some(());
    }
    let taken = pool().take_for(Origin::Copy)?;
    let copy = u64::from(taken.block);
    mark_dirty(copy);
    #[cfg(feature = "counts")]
    counts::add(
        counts::LOCKED_COPY
            + match DISPATCH.load(Ordering::Relaxed) {
                nr::READ | nr::READV | nr::PREAD64 => 0,
                nr::FSTAT | nr::NEWFSTATAT | nr::STATX => 1,
                nr::CLOCK_GETTIME | nr::GETTIMEOFDAY => 2,
                nr::GETRANDOM => 3,
                nr::CLONE | nr::CLONE3 => 4,
                nr::EXECVE | nr::EXECVEAT => 5,
                nr::MMAP | nr::MUNMAP | nr::BRK => 6,
                nr::WAIT4 | nr::WAITID => 7,
                _ => 8,
            },
        1,
    );
    copy_block(block, copy);
    name_copy(e, va, desc, copy);
    free_block(block as u32);
    Some(())
}

/// Copies pool block `source` into pool block `copy` through the physmap, and cleans the copy for
/// code, which the program may fetch from a block it never fetched from.
#[inline(never)]
pub(crate) fn copy_block(source: u64, copy: u64) {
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
pub(crate) fn name_copy(e: *mut u64, va: u64, desc: u64, copy: u64) {
    let attrs = desc & !(ADDRESS | AP_RO | COW);
    // SAFETY: the entry lies in a table of the sentry's block; the other vCPUs of the space that
    // fault meanwhile wait for the lock, which the caller holds.
    unsafe {
        core::ptr::write_volatile(e, 0);
        asm!(
            "dsb ishst",
            "tlbi vaae1is, {}",
            "dsb ish",
            "isb",
            in(reg) va >> 12,
            options(nostack)
        );
        core::ptr::write_volatile(e, (POOL_BASE + copy * BLOCK) | attrs);
        asm!("dsb ishst", "isb", options(nostack));
    }
}

/// What a program's write to a block a `fork` shares came to under the lock.
pub(crate) enum Writing {
    /// Made writable, or not (`None`: not backed, or the pool is full).
    Done(Option<()>),
    /// The block `source`, which entry `desc` names, is still shared: pool block `copy` was taken
    /// for the copy, which nothing names yet, and `source` is pinned. The copy is made after the
    /// lock is let go, then named under the lock again.
    Copy {
        source: u64,
        copy: u64,
        desc: u64,
        seen: Seen,
    },
}

/// Makes the block of `va` writable for the program's write fault, as `make_writable` does, except
/// that a block still shared is not copied under the lock when the caller holds it: the copy and
/// the pinned source are given back to the caller, to copy while the copy is its alone.
pub(crate) fn writable_fault(va: u64) -> Writing {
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
    Writing::Copy {
        source,
        copy,
        desc,
        seen,
    }
}

/// What a copy made after the lock checks when the lock is taken again: when its source
/// last became free, and the world's `fork`s. The source is pinned while it is copied, so it is not
/// freed, let go of by another space, or shared by a `fork` until the copy is made.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    freed_at: u64,
    forks: u64,
}

impl Seen {
    /// The reading for block `source`, under the lock.
    pub(crate) fn of(source: u64) -> Seen {
        Seen {
            freed_at: pool().freed_at(source as u32),
            forks: FORKS.load(Ordering::Relaxed),
        }
    }
}

/// Makes every block of `[addr, addr + len)`, which is backed, writable.
fn writable_range(addr: u64, len: u64) -> Option<()> {
    let mut at = addr;
    while at < addr + len {
        make_writable(at)?;
        // A slot that is a level 3 table is made writable a page at a time.
        at = if table_of(at).is_some() {
            (at / PAGE + 1) * PAGE
        } else {
            (at / BLOCK + 1) * BLOCK
        };
    }
    Some(())
}

/// Backs every block of `[addr, addr + len)` and makes each one the calling space may write.
pub(crate) fn back_range_mut(addr: u64, len: u64) -> Option<()> {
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
pub(crate) fn back_range(addr: u64, len: u64) -> Option<()> {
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

/// Ensures an L2 `BLOCK_DESC` at `va` is owned exclusively by this space (performing COW if
/// shared, while preserving `PROT_RO` and `UXN`) and returns its pool block index.
pub(crate) fn own_l2_block(va: u64) -> Option<u64> {
    let e = entry(va, false)?;
    let desc = read_entry(e as u64);
    if desc & 0b11 != BLOCK_DESC {
        return None;
    }
    let block = ((desc & ADDRESS) - POOL_BASE) / BLOCK;
    if desc & COW == 0 {
        return Some(block);
    }
    let clear = if desc & PROT_RO != 0 {
        COW
    } else {
        AP_RO | COW
    };
    if !pool().is_shared(block as u32) {
        write_entry(e as u64, desc & !clear);
        // SAFETY: TLB invalidation for the block.
        unsafe {
            asm!(
                "dsb ishst",
                "tlbi vaae1is, {}",
                "dsb ish",
                "isb",
                in(reg) va >> 12,
                options(nostack)
            );
        }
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
        asm!(
            "dsb ishst",
            "tlbi vaae1is, {}",
            "dsb ish",
            "isb",
            in(reg) va >> 12,
            options(nostack)
        );
        core::ptr::write_volatile(e, (POOL_BASE + copy * BLOCK) | attrs);
        asm!("dsb ishst", "isb", options(nostack));
    }
    free_block(block as u32);
    Some(copy)
}
