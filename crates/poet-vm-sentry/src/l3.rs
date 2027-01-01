//! Level 3 (4 KiB page) table pool, per-page protections, guard pages, zero-copy image page
//! mappings, and per-page copy-on-write handling.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use poet_vm_linux::counts;
use poet_vm_linux::heap::prot;
use poet_vm_linux::pool::Origin;

use crate::layout::{
    ADDRESS, AF, AP_EL0, AP_RO, ASID_SHIFT, BLOCK, BLOCK_DESC, COW, FILE, FILE_ATTRS, GUARD,
    GUARD_PAGES, L3_BLOCKS, L3_PER_BLOCK, NG, PAGE, PAGE_ATTRS, PAGE_DESC, PHYSMAP, POOL_BASE,
    PROT_HINT, PROT_RO, PXN, SH_INNER, TABLE_DESC, UXN, page_attrs, prot_extra,
};
use crate::mmu::{
    LAST_BACKED, LAST_SPACE, RO_LIVE, entry, forget_asid, mark_dirty, read_entry, write_entry,
};
use crate::sync::{fault, free_block, pool, sync_code_range, zero_blocks};

/// The pool blocks cut into level 3 tables, each its index plus one, or 0.
static L3_BLOCK: [AtomicU64; L3_BLOCKS] = [const { AtomicU64::new(0) }; L3_BLOCKS];
/// The level 3 tables free, a bit each, by block of `L3_BLOCK` and table in it.
static L3_FREE: [AtomicU64; L3_BLOCKS * L3_PER_BLOCK / 64] =
    [const { AtomicU64::new(0) }; L3_BLOCKS * L3_PER_BLOCK / 64];
/// Whether a slot was ever a level 3 table: until then no path looks for one, so a world that maps
/// no file away from the image pays nothing for them.
pub(crate) static L3_LIVE: AtomicBool = AtomicBool::new(false);

/// More pages than this are forgotten with the space's whole ASID: one invalidation, where a page
/// at a time is a broadcast each.
const FORGET_BY_PAGE: u32 = 32;

/// The physmap's address of the guest physical address `ipa`, in the pool.
pub(crate) fn physmap_of(ipa: u64) -> u64 {
    PHYSMAP + (ipa - POOL_BASE)
}

/// The pool block that a page entry names.
fn block_of(desc: u64) -> u64 {
    ((desc & ADDRESS) - POOL_BASE) / BLOCK
}

/// A zeroed level 3 table, as its guest physical address: a free one, or one of a pool block cut
/// into tables when none is free. `None` when the pool or the table blocks run out.
pub(crate) fn take_l3() -> Option<u64> {
    loop {
        if let Some((w, word)) = L3_FREE
            .iter()
            .enumerate()
            .find(|(_, w)| w.load(Ordering::Relaxed) != 0)
        {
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
    let k = L3_BLOCK
        .iter()
        .position(|b| b.load(Ordering::Relaxed) == 0)?;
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
pub(crate) fn free_l3(ipa: u64) {
    let block = (ipa - POOL_BASE) / BLOCK;
    let Some(k) = L3_BLOCK
        .iter()
        .position(|b| b.load(Ordering::Relaxed) == block + 1)
    else {
        fault();
    };
    let n = k * L3_PER_BLOCK + ((ipa % BLOCK) / PAGE) as usize;
    let word = &L3_FREE[n / 64];
    word.store(
        word.load(Ordering::Relaxed) | 1 << (n % 64),
        Ordering::Relaxed,
    );
}

/// Whether at least `n` level 3 tables can be had, taking table blocks for them now.
fn reserve_l3(n: usize) -> bool {
    // New blocks are cut while too few tables are free, even when some are.
    while L3_FREE
        .iter()
        .map(|w| w.load(Ordering::Relaxed).count_ones() as usize)
        .sum::<usize>()
        < n
    {
        if cut_l3_block().is_none() {
            return false;
        }
    }
    true
}

/// The level 3 table of the slot of `va`, as the address the sentry writes it at, when the slot is
/// one.
pub(crate) fn table_of(va: u64) -> Option<u64> {
    if !L3_LIVE.load(Ordering::Relaxed) {
        return None;
    }
    let desc = read_entry(entry(va, false)? as u64);
    (desc & 0b11 == TABLE_DESC).then(|| physmap_of(desc & ADDRESS))
}

/// The entry of the page of `va` in the level 3 table `l3`.
pub(crate) fn page_entry(l3: u64, va: u64) -> u64 {
    l3 + ((va >> 12) & 511) * 8
}

/// Whether page entry `p` names nothing and is not a guard page (default RW or PROT_HINT).
fn unbacked_page(p: u64) -> bool {
    p & 0b11 != PAGE_DESC && p & GUARD == 0
}

/// Whether page entry `p` names a valid page of its slot's block.
pub(crate) fn block_page(p: u64) -> bool {
    p & 0b11 == PAGE_DESC && p & FILE == 0
}

/// Whether page entry `p` holds a reference to its slot's pool block (valid or PROT_NONE guard).
pub(crate) fn has_pool_block(p: u64) -> bool {
    block_page(p) || (p & GUARD != 0 && p & FILE == 0 && (p & ADDRESS) >= POOL_BASE)
}

/// Makes the level 2 entry `e` of the first block a slot whose level 3 table leaves the pages below
/// `PROGRAM_LOW` unmapped: a block it named has its other pages named in the table, with its
/// attributes. `None` when no table can be had; the entry is then as it was.
pub(crate) fn guard_first_block(e: u64) -> Option<u64> {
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
pub(crate) fn ensure_l3(slot_va: u64) -> Option<u64> {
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
pub(crate) fn slot_block(l3: u64) -> Option<(u64, bool)> {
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

/// Removes the translations of the pages in `mask` of the slot at `slot_va` on every vCPU, and the
/// slot's cached table entry: by page for a few, by the calling space's ASID for more.
pub(crate) fn forget_pages(slot_va: u64, mask: &[u64; 8]) {
    counts::add(counts::PAGE_FORGETS, 1);
    let _t = counts::span(counts::PAGE_FORGET_TICKS);
    let count: u32 = mask.iter().map(|w| w.count_ones()).sum();
    // SAFETY: barriers and TLB invalidations change no data.
    unsafe {
        asm!("dsb ishst", options(nostack));
        // Any address of the slot removes the cached level 2 entry the walk used for it.
        asm!("tlbi vaae1is, {}", in(reg) slot_va >> 12, options(nostack));
        if count > FORGET_BY_PAGE {
            asm!(
                "tlbi aside1is, {}",
                in(reg) LAST_SPACE.load(Ordering::Relaxed) & !ADDRESS & (0xffff << ASID_SHIFT),
                options(nostack)
            );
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
}

/// Gives the slot of the level 3 table `l3` its block (reusing any pool block the slot already
/// holds, or taking a fresh/zeroed pool block), mapping every unbacked non-guard page with its
/// recorded protection hint or default RW+NX attributes.
pub(crate) fn fill_slot(l3: u64) -> Option<u64> {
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
        core::ptr::copy_nonoverlapping(
            (PHYSMAP + block * BLOCK) as *const u8,
            (PHYSMAP + copy * BLOCK) as *mut u8,
            BLOCK as usize,
        );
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
pub(crate) fn make_page_writable(l3: u64, va: u64) -> Option<()> {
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
    unsafe {
        core::ptr::copy_nonoverlapping((desc & ADDRESS) as *const u8, to as *mut u8, PAGE as usize);
    }
    let copied = counts::now();
    sync_code_range(to, PAGE as usize);
    let synced = counts::now();
    write_entry(pe, 0);
    forget_page(va);
    let attrs = (PAGE_DESC | AF | SH_INNER | AP_EL0 | PXN | NG) | (desc & UXN);
    write_entry(
        pe,
        (POOL_BASE + block * BLOCK + (va % BLOCK) / PAGE * PAGE) | attrs,
    );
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
pub(crate) fn back_pages(l3: u64, lo: u64, hi: u64) -> Option<()> {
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
pub(crate) fn zero_pages(l3: u64, addr: u64, n: u64) -> Option<()> {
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

/// Updates L3 page entries in `[at, hi)` within slot `slot_va` to enforce `prot_bits`.
pub(crate) fn protect_l3_range(l3: u64, slot_va: u64, at: u64, hi: u64, prot_bits: u64) {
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
pub(crate) fn unback_table(e: *mut u64, desc: u64, va: u64) {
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
pub(crate) fn map_image_pages(addr: u64, image_addr: u64, len: u64) -> Option<()> {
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
            write_entry(
                page_entry(l3, page),
                (image_addr + (page - addr)) | FILE_ATTRS,
            );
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
