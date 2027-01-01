//! Span table and protection-region bookkeeping for [`Heap`].

use crate::Memory;
use crate::errno;

use super::{
    BLOCK, Heap, MAX_REGIONS, MAX_SPANS, NO_WRITE, PAGE, ProtRegion, Span, page_span, prot,
};

impl Heap {
    /// Records the protection bits of a non-window range (a loaded ELF segment, or an `mprotect`
    /// on segments, `brk`, or stack). Later entries override earlier ones; updating the exact same
    /// range moves it to the end without consuming another slot.
    pub fn add_region(&mut self, start: u64, end: u64, prot_bits: u64) {
        let start = start / PAGE * PAGE;
        let end = end.div_ceil(PAGE) * PAGE;
        if start >= end {
            return;
        }
        let prot = (prot_bits & prot::ALL) as u8;
        if let Some(pos) = self.regions[..self.region_count]
            .iter()
            .position(|r| r.start == start && r.end == end)
        {
            self.regions.copy_within(pos + 1..self.region_count, pos);
            self.regions[self.region_count - 1] = ProtRegion { start, end, prot };
            return;
        }
        if self.region_count < MAX_REGIONS {
            self.regions[self.region_count] = ProtRegion { start, end, prot };
            self.region_count += 1;
        } else {
            self.regions.copy_within(1..MAX_REGIONS, 0);
            self.regions[MAX_REGIONS - 1] = ProtRegion { start, end, prot };
        }
    }

    /// The protection bits (`PROT_*`) at guest address `addr`, or `None` when `addr` is unmapped.
    pub fn prot_at(&self, addr: u64) -> Option<u8> {
        if (self.lo..self.hi).contains(&addr) {
            return self.spans[..self.count]
                .iter()
                .position(|s| (s.start()..s.end()).contains(&addr))
                .map(|i| self.prots[i] & prot::ALL as u8);
        }
        if let Some(r) = self.regions[..self.region_count]
            .iter()
            .rev()
            .find(|r| (r.start..r.end).contains(&addr))
        {
            return Some(r.prot);
        }
        if (self.floor..self.brk_end()).contains(&addr)
            || (self.stack.start()..self.stack.end()).contains(&addr)
        {
            return Some((prot::READ | prot::WRITE) as u8);
        }
        None
    }

    /// The uniform non-zero protection of the whole 2 MiB block at `block_va`, if every mapped
    /// range intersecting that block shares the same non-zero protection and the block is safe to
    /// back as a single level 2 block descriptor. Returns `None` when per-page level 3 entries are
    /// needed (mixed protections, `PROT_NONE` guard pages, explicit segment/override regions, or
    /// the low guard block at address 0).
    pub fn block_prot(&self, block_va: u64) -> Option<u8> {
        if block_va == 0 {
            return None;
        }
        let block_end = block_va.checked_add(BLOCK)?;
        let overlaps = |a: u64, b: u64| a < block_end && block_va < b;
        if self.regions[..self.region_count]
            .iter()
            .any(|r| overlaps(r.start, r.end))
        {
            return None;
        }
        let mut uniform: Option<u8> = None;
        let mut merge = |p: u8| -> bool {
            if p == 0 {
                return false;
            }
            match uniform {
                Some(u) => u == p,
                None => {
                    uniform = Some(p);
                    true
                }
            }
        };
        for i in 0..self.count {
            let s = self.spans[i];
            if overlaps(s.start(), s.end()) && !merge(self.prots[i] & prot::ALL as u8) {
                return None;
            }
        }
        let rw = (prot::READ | prot::WRITE) as u8;
        if overlaps(self.floor, self.brk_end()) && !merge(rw) {
            return None;
        }
        if overlaps(self.stack.start(), self.stack.end()) && !merge(rw) {
            return None;
        }
        uniform
    }

    /// Whether any byte of `[start, end)` is in use: a span, the break or the stack.
    pub(super) fn in_use(&self, start: u64, end: u64) -> bool {
        let overlaps = |a: u64, b: u64| a < end && start < b;
        overlaps(self.floor, self.brk_end())
            || overlaps(self.stack.start(), self.stack.end())
            || self.spans[..self.count]
                .iter()
                .any(|s| overlaps(s.start(), s.end()))
    }

    /// The highest free range of `len` bytes in the window, above the break where they share it.
    pub(super) fn find(&self, len: u64) -> Option<u64> {
        let floor = self.lo.max(self.brk_end());
        let mut top = self.hi;
        for s in self.spans[..self.count].iter().rev() {
            if top >= s.end() && top - s.end() >= len && top - len >= floor {
                return Some(top - len);
            }
            top = top.min(s.start());
        }
        (top >= floor && top - floor >= len).then(|| top - len)
    }

    /// Takes `[start, end)` out of the mappings, splitting a span that holds it. `ENOMEM` when a
    /// split would need more spans than there are, and then nothing changes.
    pub(super) fn remove(&mut self, start: u64, end: u64) -> Result<(), i64> {
        let splits = self.spans[..self.count]
            .iter()
            .any(|s| s.start() < start && s.end() > end);
        if splits && self.count == MAX_SPANS {
            return Err(errno::ENOMEM);
        }
        let mut out = 0;
        let mut i = 0;
        let mut tail = None;
        while i < self.count {
            let s = self.spans[i];
            let p = self.prots[i];
            i += 1;
            if s.end() <= start || s.start() >= end {
                self.spans[out] = s;
                self.prots[out] = p;
                out += 1;
                continue;
            }
            if s.start() < start {
                self.spans[out] = Span::new(s.start(), start);
                self.prots[out] = p;
                out += 1;
            }
            if s.end() > end {
                tail = Some((out, Span::new(end, s.end()), p));
            }
        }
        self.count = out;
        if let Some((at, span, prot)) = tail {
            self.spans.copy_within(at..self.count, at + 1);
            self.prots.copy_within(at..self.count, at + 1);
            self.spans[at] = span;
            self.prots[at] = prot;
            self.count += 1;
        }
        Ok(())
    }

    /// Adds `[start, end)` with `prot`, which overlaps no span, merging it with touching spans
    /// that carry the same protection.
    pub(super) fn insert(&mut self, start: u64, end: u64, prot: u8) -> Result<(), i64> {
        let at = self.spans[..self.count].partition_point(|s| s.end() <= start);
        let joins_left = at > 0 && self.spans[at - 1].end() == start && self.prots[at - 1] == prot;
        let joins_right =
            at < self.count && self.spans[at].start() == end && self.prots[at] == prot;
        match (joins_left, joins_right) {
            (true, true) => {
                self.spans[at - 1].end_page = self.spans[at].end_page;
                self.spans.copy_within(at + 1..self.count, at);
                self.prots.copy_within(at + 1..self.count, at);
                self.count -= 1;
            }
            (true, false) => self.spans[at - 1].end_page = (end / PAGE) as u32,
            (false, true) => self.spans[at].start_page = (start / PAGE) as u32,
            (false, false) => {
                if self.count == MAX_SPANS {
                    return Err(errno::ENOMEM);
                }
                self.spans.copy_within(at..self.count, at + 1);
                self.prots.copy_within(at..self.count, at + 1);
                self.spans[at] = Span::new(start, end);
                self.prots[at] = prot;
                self.count += 1;
            }
        }
        Ok(())
    }

    /// Whether replacing the protection of window range `[start, end)` can fit in `MAX_SPANS`.
    pub(super) fn can_reprotect(&self, start: u64, end: u64, prot: u8) -> bool {
        let mut removed = 0usize;
        let mut split = false;
        for i in 0..self.count {
            let s = self.spans[i];
            if s.end() <= start || s.start() >= end {
                continue;
            }
            if s.start() <= start && s.end() >= end && self.prots[i] == prot {
                return true;
            }
            if s.start() < start && s.end() > end {
                split = true;
            } else if s.start() >= start && s.end() <= end {
                removed += 1;
            }
        }
        let after_remove = if split {
            self.count + 1
        } else {
            self.count - removed
        };
        after_remove < MAX_SPANS
    }

    /// Sets the protection metadata of window range `[start, end)`, optionally marking it
    /// non-promotable to `PROT_WRITE` (`no_write`).
    pub(crate) fn set_span_prot_flags(
        &mut self,
        addr: u64,
        len: u64,
        prot_bits: u64,
        no_write: bool,
    ) -> Result<(), i64> {
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        if span == 0 {
            return Ok(());
        }
        let end = addr.checked_add(span).ok_or(errno::ENOMEM)?;
        let prot = (prot_bits & prot::ALL) as u8 | if no_write { NO_WRITE } else { 0 };
        if !self.can_reprotect(addr, end, prot) {
            return Err(errno::ENOMEM);
        }
        self.remove(addr, end)?;
        self.insert(addr, end, prot)
    }

    /// Gives the memory every whole 2 MiB block of `[start, end)` that nothing maps any more.
    pub(super) fn release_unused(&self, mem: &mut impl Memory, start: u64, end: u64) {
        let mut block = start / BLOCK * BLOCK;
        while block < end {
            if !self.in_use(block, block + BLOCK) {
                mem.release(block, BLOCK);
            }
            block += BLOCK;
        }
    }
}
