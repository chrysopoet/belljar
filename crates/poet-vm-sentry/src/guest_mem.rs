//! `GuestMemory` (`Memory` implementation for the EL1 sentry) and deferred forked-child TID copy.

use core::arch::asm;
use core::sync::atomic::Ordering;

use poet_vm_linux::counts;
use poet_vm_linux::heap::prot;
use poet_vm_linux::{
    Heap, INOTIFY_AREA, MAX_PROCS, Memory, PIPE_SIZE, PIPES, PIPES_PER_BLOCK, Ram, Release,
    WAIT_WORDS,
};

use crate::STATE;
use crate::l3::{
    block_page, ensure_l3, forget_pages, free_l3, has_pool_block, map_image_pages, page_entry,
    physmap_of, protect_l3_range, slot_block, table_of, take_l3, zero_pages,
};
use crate::layout::{
    ADDRESS, AP_RO, ASID_SHIFT, BLOCK, BLOCK_DESC, CONTROL_BOUNDARY, CONTROL_RAM, COW, GUARD,
    IMAGE_BASE, PAGE, PAGE_DESC, PHYSMAP, PHYSMAP_L1, PIPES_VA, POOL_BASE, PROGRAM_LOW, PROT_HINT,
    PROT_RO, RECORDS_VA, SENTRY_AREA, SIGRETURN_VA, STACK_ATTRS, TABLE_DESC, TABLES, WAIT_WORDS_AT,
    WATCHES_VA, block_attrs, compact_build, prot_extra, read_only_list, read_u64,
};
use crate::mmu::{
    COW_LIVE, LAST_BACKED, LAST_SPACE, RO_LIVE, SPACES_MADE, Writing, back_as, back_range,
    back_range_mut, backed, copy_block, entry, forget_asid, free_table, in_program, mark_dirty,
    name_copy, own_l2_block, read_entry, shared_l1, take_table, ttbr0, unback, writable_fault,
    write_entry,
};
use crate::sync::{
    FORKS, PINS, deferred, fault, free_block, host_link_call, lock, pool, slot, sync_code_range,
    unpin, zero_blocks,
};

/// The child's only thread is still starting. Its original entry stays read-only
/// during the copy. The ID word is written before the host starts the child.
pub(crate) struct ChildCopy {
    addr: u64,
    tid: u32,
    source: u64,
    copy: u64,
    desc: u64,
}

impl ChildCopy {
    pub(crate) fn abandon(self) {
        PINS[self.source as usize].fetch_sub(1, Ordering::Release);
        free_block(self.copy as u32);
    }

    #[inline(never)]
    pub(crate) fn finish(self, child: u32, space: u64) {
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
pub(crate) struct GuestMemory {
    pub(crate) child_copy: Option<ChildCopy>,
    pub(crate) image_len: u64,
    /// The block `execve` stages in, in the physmap, or 0.
    pub(crate) stage: u64,
    /// The level 1 table of each address space by ASID; 0 is the first space's, at `TABLES`.
    pub(crate) spaces: [u64; MAX_PROCS + 1],
    /// Whether the block of the spaces' records is backed.
    pub(crate) records: bool,
    /// Whether the block of inotify's watches is backed.
    pub(crate) watches: bool,
}

impl GuestMemory {
    fn inside(addr: u64, len: usize, (lo, hi): (u64, u64)) -> bool {
        addr >= lo && addr.checked_add(len as u64).is_some_and(|end| end <= hi)
    }

    /// The `TTBR0_EL1` of space `id`: its level 1 table and its ASID.
    pub(crate) fn ttbr_of(&self, id: u32) -> u64 {
        self.spaces
            .get(id as usize)
            .map_or(0, |&l1| l1 | u64::from(id) << ASID_SHIFT)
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
        let Some(e) = entry(addr, false) else {
            return false;
        };
        let old = read_entry(e as u64);
        if old & 0b11 != BLOCK_DESC || old & COW == 0 || old & PROT_RO != 0 {
            return false;
        }
        let Writing::Copy {
            source, copy, desc, ..
        } = writable_fault(addr)
        else {
            return false;
        };
        self.child_copy = Some(ChildCopy {
            addr,
            tid,
            source,
            copy,
            desc,
        });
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
        if !aligned
            || !in_program(addr, len)
            || !Self::inside(
                image_addr,
                len as usize,
                (IMAGE_BASE, IMAGE_BASE + self.image_len),
            )
        {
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
        if len == 0
            || !addr.is_multiple_of(PAGE)
            || !len.is_multiple_of(PAGE)
            || !in_program(addr, len)
        {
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
        Some(Ram {
            total,
            free: total.saturating_sub(used),
        })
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
        pipe < PIPES
            && back_as(
                PIPES_VA + (pipe / PIPES_PER_BLOCK) as u64 * BLOCK,
                STACK_ATTRS,
            )
            .is_some()
    }

    fn pipe_copy(
        &mut self,
        pipe: usize,
        at: usize,
        addr: u64,
        len: usize,
        into_pipe: bool,
    ) -> Option<()> {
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
                write_entry(
                    l2 + j * 8,
                    if level3 && e & 0b11 == TABLE_DESC {
                        0
                    } else {
                        e
                    },
                );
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
                    let (mine, copy) = (
                        physmap_of(e & ADDRESS),
                        physmap_of(read_entry(copy + j * 8) & ADDRESS),
                    );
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
