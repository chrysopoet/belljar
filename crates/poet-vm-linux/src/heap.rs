//! The program's address space (poet-vm): its loaded segments, its break, its
//! anonymous mappings and its stack, answered by the sentry with no host call.
//!
//! The break grows up from `base` to `brk_limit`. Mappings are spans of 4 KiB pages in the window
//! `[lo, hi)`, placed from the top down, or where `MAP_FIXED` asks. The stack is a range of its
//! own. What backs a page is the memory's concern (`Memory`): a mapping costs nothing until it is
//! touched, a page mapped again is zeroed through `Memory::zero`, and a 2 MiB block that nothing
//! maps any more is given to `Memory::release`, so the pool can take it back.

use crate::Memory;
use crate::errno;

/// A page of the guest, as Linux counts it.
pub const PAGE: u64 = 4096;
/// `len` rounded up to whole pages, or `None` when that overflows: a length from the program is
/// untrusted, and an overflow must be an errno, never a panic.
pub(crate) fn page_span(len: u64) -> Option<u64> {
    Some(len.checked_add(PAGE - 1)? / PAGE * PAGE)
}

pub use crate::pool::BLOCK;

/// The most spans a program's mappings take. Neighbouring spans with matching protections are
/// merged, so a program's libraries, arenas and thread stacks take a few each; past it, `mmap` is
/// `ENOMEM`.
pub const MAX_SPANS: usize = 1536;
/// Highest guest address representable in a page-granule [`Span`] (16 TiB, well above 39-bit VAs).
const MAX_PAGE_ADDR: u64 = u32::MAX as u64 * PAGE;
/// The most explicit protection regions outside the mappings window (loaded ELF segments plus
/// `mprotect` updates on segments, `brk`, or stack).
const MAX_REGIONS: usize = 64;

/// `mmap` protection bits, as Linux has them.
pub mod prot {
    /// Read.
    pub const READ: u64 = 1;
    /// Write.
    pub const WRITE: u64 = 2;
    /// Run.
    pub const EXEC: u64 = 4;
    /// Every protection a mapping may ask for, enforced in hardware page tables.
    pub const ALL: u64 = READ | WRITE | EXEC;
}
/// `mmap` flags.
pub mod map {
    /// Shared with other processes: refused for anonymous memory; a read-only file mapping may
    /// be shared, as its pages never change.
    pub const SHARED: u64 = 0x01;
    /// A private copy.
    pub const PRIVATE: u64 = 0x02;
    /// At the address given, replacing what was there.
    pub const FIXED: u64 = 0x10;
    /// At the address given, only if nothing is there: `EEXIST` otherwise.
    pub const FIXED_NOREPLACE: u64 = 0x10_0000;
    /// Not backed by a file; without it, the mapping is of a file.
    pub const ANONYMOUS: u64 = 0x20;
}
/// `mremap` flags.
pub mod remap {
    /// The mapping may move when it cannot grow where it is.
    pub const MAYMOVE: u64 = 1;
    /// To the address given: not supported.
    pub const FIXED: u64 = 2;
    /// Leave the old range mapped: not supported.
    pub const DONTUNMAP: u64 = 4;
}
/// `madvise` advice, as Linux numbers it.
pub mod advice {
    /// No special treatment.
    pub const NORMAL: u64 = 0;
    /// The pages are not needed: they read as zero afterwards.
    pub const DONTNEED: u64 = 4;
    /// As `DONTNEED`, lazily.
    pub const FREE: u64 = 8;
}

/// Flag bit in `Heap::prots` for a read-only `MAP_SHARED` mapping whose protection cannot be
/// promoted to `PROT_WRITE` by `mprotect`.
const NO_WRITE: u8 = 1 << 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start_page: u32,
    end_page: u32,
}

impl Span {
    const EMPTY: Span = Span {
        start_page: 0,
        end_page: 0,
    };

    fn new(start: u64, end: u64) -> Span {
        Span {
            start_page: (start / PAGE) as u32,
            end_page: (end / PAGE) as u32,
        }
    }

    fn start(self) -> u64 {
        u64::from(self.start_page) * PAGE
    }

    fn end(self) -> u64 {
        u64::from(self.end_page) * PAGE
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ProtRegion {
    start: u64,
    end: u64,
    prot: u8,
}

/// The program's address space: where its break, its mappings and its stack are.
#[derive(Clone)]
pub struct Heap {
    /// The program's memory starts here: its loaded segments are in `[floor, base)`.
    floor: u64,
    base: u64,
    brk: u64,
    brk_limit: u64,
    /// The window of the mappings, `[lo, hi)`.
    lo: u64,
    hi: u64,
    /// The stack, `[start, end)`: always mapped, backed when touched.
    stack: Span,
    /// The mappings, sorted and apart.
    spans: [Span; MAX_SPANS],
    /// The `PROT_*` bits of each mapping in `spans`, parallel to `spans`.
    prots: [u8; MAX_SPANS],
    count: usize,
    /// Explicit protection ranges outside the window (loaded ELF segments and `mprotect` on
    /// segments, `brk`, or stack); later entries take precedence over earlier ones.
    regions: [ProtRegion; MAX_REGIONS],
    region_count: usize,
    /// The other place a program's segments and break may be, `[start, end)`, such as the low one
    /// for a program linked below the sentry's block: the current one is `[floor,
    /// brk_limit)`. Both are below 4 GiB, so it takes 8 bytes. `(0, 0)` is none.
    other: (u32, u32),
}

impl Heap {
    /// Region of a covered fault. Adjacent mappings may have merged into one span.
    #[cfg(feature = "counts")]
    pub(crate) fn fault_origin(&self, addr: u64) -> crate::pool::Origin {
        use crate::pool::Origin;
        if (self.floor..self.base).contains(&addr) {
            Origin::Segment
        } else if (self.base..self.brk_end()).contains(&addr) {
            Origin::Break
        } else if (self.stack.start()..self.stack.end()).contains(&addr) {
            Origin::Stack
        } else if self.spans[..self.count]
            .iter()
            .any(|s| (s.start()..s.end()).contains(&addr) && s.end() - s.start() < BLOCK)
        {
            Origin::SmallMapping
        } else {
            Origin::LargeMapping
        }
    }

    /// An address space with nothing in it: every call that needs memory is `ENOMEM`.
    pub const EMPTY: Heap = Heap {
        floor: 0,
        base: 0,
        brk: 0,
        brk_limit: 0,
        lo: 0,
        hi: 0,
        stack: Span::EMPTY,
        spans: [Span::EMPTY; MAX_SPANS],
        prots: [0; MAX_SPANS],
        count: 0,
        regions: [ProtRegion {
            start: 0,
            end: 0,
            prot: 0,
        }; MAX_REGIONS],
        region_count: 0,
        other: (0, 0),
    };

    /// Makes this record equal to `src`, copying only the spans `src` uses. The spans
    /// past `count` are never read, so what this record held there stays and does no harm. A move
    /// between address spaces costs the mappings the two processes have, not the whole record.
    pub(crate) fn copy_from(&mut self, src: &Heap) {
        self.floor = src.floor;
        self.base = src.base;
        self.brk = src.brk;
        self.brk_limit = src.brk_limit;
        self.lo = src.lo;
        self.hi = src.hi;
        self.stack = src.stack;
        self.spans[..src.count].copy_from_slice(&src.spans[..src.count]);
        self.prots[..src.count].copy_from_slice(&src.prots[..src.count]);
        self.count = src.count;
        self.regions[..src.region_count].copy_from_slice(&src.regions[..src.region_count]);
        self.region_count = src.region_count;
        self.other = src.other;
    }

    /// An address space whose break and mappings share `[base, limit)`: the break grows up from
    /// `base`, mappings come down from `limit`. Both ends 4 KiB aligned, `base < limit`.
    pub fn new(base: u64, limit: u64) -> Option<Heap> {
        Heap::split(base, limit, base, limit)
    }

    /// An address space whose break grows in `[base, brk_limit)` and whose mappings are in the
    /// window `[lo, hi)`, above it. Every bound 4 KiB aligned.
    pub fn split(base: u64, brk_limit: u64, lo: u64, hi: u64) -> Option<Heap> {
        let aligned = [base, brk_limit, lo, hi]
            .iter()
            .all(|v| v % PAGE == 0 && *v <= MAX_PAGE_ADDR);
        let shared = lo == base && hi == brk_limit;
        if !aligned || base >= brk_limit || lo >= hi || !(shared || brk_limit <= lo) {
            return None;
        }
        Some(Heap {
            floor: base,
            base,
            brk: base,
            brk_limit,
            lo,
            hi,
            ..Heap::EMPTY
        })
    }

    /// The same address space with the program's loaded segments in `[floor, base)`:
    /// `mprotect` and `munmap` there answer 0 and change nothing.
    pub fn with_floor(mut self, floor: u64) -> Option<Heap> {
        if floor > self.base || !floor.is_multiple_of(PAGE) {
            return None;
        }
        self.floor = floor;
        Some(self)
    }

    /// The same address space with the stack at `[start, end)`, which is always mapped.
    pub fn with_stack(mut self, start: u64, end: u64) -> Option<Heap> {
        if start >= end
            || !start.is_multiple_of(PAGE)
            || !end.is_multiple_of(PAGE)
            || end > MAX_PAGE_ADDR
        {
            return None;
        }
        self.stack = Span::new(start, end);
        Some(self)
    }

    /// The memory a program's segments may take: from the floor to the break's limit.
    pub fn program_range(&self) -> (u64, u64) {
        (self.floor, self.brk_limit)
    }

    /// The same address space that also allows a program in `other`, a range below the window
    /// that does not meet the current one. `None` when it is not aligned, empty, above
    /// the window's start or 4 GiB, or meets the current range.
    pub fn with_other_range(mut self, other: (u64, u64)) -> Option<Heap> {
        let current = (self.floor, self.brk_limit);
        let apart = other.1 <= current.0 || current.1 <= other.0;
        let aligned = other.0.is_multiple_of(PAGE) && other.1.is_multiple_of(PAGE);
        let small = other.1 <= u64::from(u32::MAX) && current.1 <= u64::from(u32::MAX);
        if other.0 >= other.1 || !aligned || !small || other.1 > self.lo || !apart {
            return None;
        }
        self.other = (other.0 as u32, other.1 as u32);
        Some(self)
    }

    /// Every place a program may be loaded, the higher, usual one first: the current range and
    /// the one of [`Heap::with_other_range`], when there is one.
    pub fn program_ranges(&self) -> [(u64, u64); 2] {
        let current = self.program_range();
        let other = (u64::from(self.other.0), u64::from(self.other.1));
        if other == (0, 0) {
            [current, (0, 0)]
        } else if current.0 > other.0 {
            [current, other]
        } else {
            [other, current]
        }
    }

    /// [`Heap::restart`] in `range`, one of [`Heap::program_ranges`]: the floor and the break's
    /// limit become its ends. `None` when it is not one of them.
    pub fn restart_in(&self, base: u64, range: (u64, u64)) -> Option<Heap> {
        let mut moved = self.clone();
        if range != self.program_range() {
            if range != (u64::from(self.other.0), u64::from(self.other.1)) || range == (0, 0) {
                return None;
            }
            // The range left is the other one now.
            moved.other = (self.floor as u32, self.brk_limit as u32);
            (moved.floor, moved.brk_limit) = range;
        }
        moved.restart(base)
    }

    /// The top of the stack.
    pub fn stack_end(&self) -> u64 {
        self.stack.end()
    }

    /// The free 2 MiB block between the mappings' window and the stack, which neither the program
    /// nor any mapping uses, if there is one: `execve` stages its arguments there.
    pub fn gap(&self) -> Option<u64> {
        let start = self.hi.div_ceil(BLOCK) * BLOCK;
        (self.hi != 0 && start.checked_add(BLOCK)? <= self.stack.start()).then_some(start)
    }

    /// Gives up the whole address space, as `execve` does: every 2 MiB block that held
    /// a segment, the break, a mapping or the stack goes to `Memory::release`, each range rounded
    /// out to whole blocks, so nothing of the program is left. Nothing is mapped afterwards.
    pub fn release_all(&mut self, mem: &mut impl Memory) {
        let out = |mem: &mut dyn FnMut(u64, u64), start: u64, end: u64| {
            if start < end {
                let first = start / BLOCK * BLOCK;
                mem(first, end.div_ceil(BLOCK) * BLOCK - first);
            }
        };
        let mut release = |addr, len| mem.release(addr, len);
        out(&mut release, self.floor, self.brk_end());
        for s in self.spans[..self.count].iter() {
            out(&mut release, s.start(), s.end());
        }
        out(&mut release, self.stack.start(), self.stack.end());
        self.brk = self.base;
        self.count = 0;
        self.region_count = 0;
    }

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

    /// The same address space, empty, with its break starting at `base`: the window,
    /// the stack and the floor are kept. `None` when `base` is not below the break's limit.
    pub fn restart(&self, base: u64) -> Option<Heap> {
        let shared = self.lo == self.base && self.hi == self.brk_limit;
        let (lo, hi) = if shared {
            (base, self.brk_limit)
        } else {
            (self.lo, self.hi)
        };
        let mut heap = Heap::split(base, self.brk_limit, lo, hi)?.with_floor(self.floor)?;
        heap.other = self.other;
        if self.stack.end() > self.stack.start() {
            heap.with_stack(self.stack.start(), self.stack.end())
        } else {
            Some(heap)
        }
    }

    fn in_loaded(&self, addr: u64, len: u64) -> bool {
        addr >= self.floor && addr.checked_add(len).is_some_and(|e| e <= self.base)
    }

    fn brk_end(&self) -> u64 {
        self.brk.div_ceil(PAGE) * PAGE
    }

    /// Whether every byte of `[addr, addr + len)` is mapped: a loaded segment, the break, a
    /// mapping or the stack. A touch there is backed; anywhere else it is the program's fault.
    pub fn covers(&self, addr: u64, len: u64) -> bool {
        let Some(end) = addr.checked_add(len.max(1)) else {
            return false;
        };
        let mut at = addr;
        while at < end {
            let reach = if (self.floor..self.brk_end()).contains(&at) {
                self.brk_end()
            } else if (self.stack.start()..self.stack.end()).contains(&at) {
                self.stack.end()
            } else {
                match self.spans[..self.count]
                    .iter()
                    .find(|s| (s.start()..s.end()).contains(&at))
                {
                    Some(s) => s.end(),
                    None => return false,
                }
            };
            at = reach;
        }
        true
    }

    /// Whether any byte of `[start, end)` is in use: a span, the break or the stack.
    fn in_use(&self, start: u64, end: u64) -> bool {
        let overlaps = |a: u64, b: u64| a < end && start < b;
        overlaps(self.floor, self.brk_end())
            || overlaps(self.stack.start(), self.stack.end())
            || self.spans[..self.count]
                .iter()
                .any(|s| overlaps(s.start(), s.end()))
    }

    /// The highest free range of `len` bytes in the window, above the break where they share it.
    fn find(&self, len: u64) -> Option<u64> {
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
    fn remove(&mut self, start: u64, end: u64) -> Result<(), i64> {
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
    fn insert(&mut self, start: u64, end: u64, prot: u8) -> Result<(), i64> {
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
    fn can_reprotect(&self, start: u64, end: u64, prot: u8) -> bool {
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
    fn release_unused(&self, mem: &mut impl Memory, start: u64, end: u64) {
        let mut block = start / BLOCK * BLOCK;
        while block < end {
            if !self.in_use(block, block + BLOCK) {
                mem.release(block, BLOCK);
            }
            block += BLOCK;
        }
    }

    /// `brk`: moves the program break to `addr` if it can, and gives the break as it is after.
    /// `addr` 0, below the base, or past the limit gives the break unchanged.
    pub fn brk(&mut self, mem: &mut impl Memory, addr: u64) -> u64 {
        if addr == 0 || addr < self.base || addr > self.brk_limit {
            return self.brk;
        }
        let new_end = addr.div_ceil(PAGE) * PAGE;
        let old_end = self.brk_end();
        if new_end > old_end {
            let over = self.spans[..self.count]
                .iter()
                .any(|s| s.start() < new_end && old_end < s.end());
            if over || mem.zero(old_end, (new_end - old_end) as usize).is_none() {
                return self.brk;
            }
            self.brk = addr;
        } else {
            self.brk = addr;
            if new_end < old_end {
                self.release_unused(mem, new_end, old_end);
            }
        }
        self.brk
    }

    /// `mmap` of anonymous memory: private, in the window, its pages zero.
    pub fn mmap(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        prot_bits: u64,
        flags: u64,
    ) -> Result<u64, i64> {
        if flags & map::SHARED != 0 {
            return Err(errno::ENOSYS);
        }
        if flags & map::ANONYMOUS == 0 {
            return Err(errno::ENODEV);
        }
        if flags & map::PRIVATE == 0 || len == 0 || prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        if flags & (map::FIXED | map::FIXED_NOREPLACE) != 0 {
            return self.take_at_prot(mem, addr, len, flags & map::FIXED != 0, prot_bits);
        }
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        let mut at = self.find(span).ok_or(errno::ENOMEM)?;
        if mem.align_large_mappings() && span >= BLOCK / 2 && self.count + 1 < MAX_SPANS {
            let aligned = at / BLOCK * BLOCK;
            if aligned >= self.lo.max(self.brk_end()) && !self.in_use(aligned, at + span) {
                at = aligned;
            }
        }
        mem.zero(at, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(at, at + span, prot_bits as u8)?;
        if mem.protect(at, span, prot_bits).is_none() {
            let _ = self.remove(at, at + span);
            return Err(errno::ENOMEM);
        }
        Ok(at)
    }

    /// Maps `len` bytes at `addr`, in the window, with read-write protection: with `replace`,
    /// over what was there; without it, `EEXIST` if anything is.
    pub fn take_at(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        replace: bool,
    ) -> Result<u64, i64> {
        self.take_at_prot(mem, addr, len, replace, prot::READ | prot::WRITE)
    }

    /// Maps `len` bytes at `addr`, in the window, with `prot_bits`.
    pub fn take_at_prot(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        replace: bool,
        prot_bits: u64,
    ) -> Result<u64, i64> {
        if !addr.is_multiple_of(PAGE) || len == 0 || prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        let end = addr.checked_add(span).ok_or(errno::ENOMEM)?;
        if addr < self.lo.max(self.brk_end()) || end > self.hi {
            return Err(errno::ENOMEM);
        }
        if !replace && self.in_use(addr, end) {
            return Err(errno::EEXIST);
        }
        if !self.can_reprotect(addr, end, prot_bits as u8) {
            return Err(errno::ENOMEM);
        }
        self.remove(addr, end)?;
        mem.zero(addr, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(addr, end, prot_bits as u8)?;
        if mem.protect(addr, span, prot_bits).is_none() {
            let _ = self.remove(addr, end);
            return Err(errno::ENOMEM);
        }
        Ok(addr)
    }

    /// `munmap`: the range is no longer mapped, and blocks nothing maps go back to the memory.
    pub fn munmap(&mut self, mem: &mut impl Memory, addr: u64, len: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) || len == 0 {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if self.in_loaded(addr, span) {
            return 0;
        }
        let Some(end) = addr.checked_add(span) else {
            return -errno::EINVAL;
        };
        if addr < self.lo || end > self.hi {
            return -errno::EINVAL;
        }
        if let Err(e) = self.remove(addr, end) {
            return -e;
        }
        self.release_unused(mem, addr, end);
        mem.unmap(addr, end - addr);
        0
    }

    /// `mremap` of a mapping in the window: a smaller one gives back its tail; a larger one grows
    /// where it is when the pages after it are free, or, with [`remap::MAYMOVE`], moves to a new
    /// place with its bytes, and the old range is no longer mapped. Gives the mapping's address.
    /// `MREMAP_FIXED` and `MREMAP_DONTUNMAP` are `ENOSYS`.
    pub fn mremap(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        old_len: u64,
        new_len: u64,
        flags: u64,
    ) -> Result<u64, i64> {
        if flags & !(remap::MAYMOVE | remap::FIXED | remap::DONTUNMAP) != 0
            || !addr.is_multiple_of(PAGE)
            || new_len == 0
        {
            return Err(errno::EINVAL);
        }
        if flags & (remap::FIXED | remap::DONTUNMAP) != 0 {
            return Err(errno::ENOSYS);
        }
        let old_span = page_span(old_len).ok_or(errno::EINVAL)?;
        let new_span = page_span(new_len).ok_or(errno::ENOMEM)?;
        let old_end = addr.checked_add(old_span).ok_or(errno::EFAULT)?;
        // Linux takes an old length of 0 as a second mapping of shared memory, which no mapping
        // here is.
        if old_span == 0 {
            return Err(errno::EINVAL);
        }
        if addr < self.lo || old_end > self.hi || !self.covers(addr, old_span) {
            return Err(errno::EFAULT);
        }
        if new_span <= old_span {
            if new_span < old_span {
                self.remove(addr + new_span, old_end)?;
                self.release_unused(mem, addr + new_span, old_end);
                mem.unmap(addr + new_span, old_end - (addr + new_span));
            }
            return Ok(addr);
        }
        let orig_prot = self
            .prot_at(addr)
            .unwrap_or((prot::READ | prot::WRITE) as u8);
        if let Some(new_end) = addr.checked_add(new_span)
            && new_end <= self.hi
            && !self.in_use(old_end, new_end)
        {
            mem.zero(old_end, (new_end - old_end) as usize)
                .ok_or(errno::ENOMEM)?;
            self.insert(old_end, new_end, orig_prot)?;
            let _ = mem.protect(old_end, new_end - old_end, u64::from(orig_prot));
            return Ok(addr);
        }
        if flags & remap::MAYMOVE == 0 {
            return Err(errno::ENOMEM);
        }
        let at = self.find(new_span).ok_or(errno::ENOMEM)?;
        mem.zero(at, new_span as usize).ok_or(errno::ENOMEM)?;
        let mut page = [0u8; PAGE as usize];
        for off in (0..old_span).step_by(PAGE as usize) {
            page.copy_from_slice(mem.bytes(addr + off, PAGE as usize).ok_or(errno::EFAULT)?);
            mem.bytes_mut(at + off, PAGE as usize)
                .ok_or(errno::ENOMEM)?
                .copy_from_slice(&page);
        }
        self.remove(addr, old_end)?;
        if let Err(e) = self.insert(at, at + new_span, orig_prot) {
            // Putting back what was just taken out needs no span more than there was.
            let _ = self.insert(addr, old_end, orig_prot);
            return Err(e);
        }
        let _ = mem.protect(at, new_span, u64::from(orig_prot));
        self.release_unused(mem, addr, old_end);
        mem.unmap(addr, old_end - addr);
        Ok(at)
    }

    /// Whether every byte of `[addr, addr + len)` is mapped: a loaded segment or what
    /// [`Heap::covers`] covers.
    pub fn maps(&self, addr: u64, len: u64) -> bool {
        self.in_loaded(addr, len) || self.covers(addr, len)
    }

    /// `mprotect`: updates tracked protections and enforces them through `Memory::protect`.
    pub fn mprotect(&mut self, mem: &mut impl Memory, addr: u64, len: u64, prot_bits: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if !self.maps(addr, span) {
            return -errno::ENOMEM;
        }
        if prot_bits & !prot::ALL != 0 {
            return -errno::EINVAL;
        }
        if span == 0 {
            return 0;
        }
        let Some(end) = addr.checked_add(span) else {
            return -errno::ENOMEM;
        };
        if addr >= self.lo && end <= self.hi {
            let mut has_no_write = false;
            let mut all_no_write = true;
            for i in 0..self.count {
                let s = self.spans[i];
                if s.end() <= addr || s.start() >= end {
                    continue;
                }
                if self.prots[i] & NO_WRITE != 0 {
                    has_no_write = true;
                } else {
                    all_no_write = false;
                }
            }
            if has_no_write && prot_bits & prot::WRITE != 0 {
                return -errno::EACCES;
            }
            let keep_no_write = has_no_write && all_no_write;
            let target_prot =
                (prot_bits & prot::ALL) as u8 | if keep_no_write { NO_WRITE } else { 0 };
            if !self.can_reprotect(addr, end, target_prot) {
                return -errno::ENOMEM;
            }
            if mem.protect(addr, span, prot_bits).is_none() {
                return -errno::ENOMEM;
            }
            if let Err(e) = self.set_span_prot_flags(addr, span, prot_bits, keep_no_write) {
                return -e;
            }
        } else {
            if mem.protect(addr, span, prot_bits).is_none() {
                return -errno::ENOMEM;
            }
            self.add_region(addr, end, prot_bits);
        }
        0
    }

    /// `madvise`: `DONTNEED` and `FREE` leave the range mapped and reading as zero: its whole
    /// blocks go back to the memory, and the pages at its edges are zeroed.
    pub fn madvise(&mut self, mem: &mut impl Memory, addr: u64, len: u64, advice_nr: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) {
            return -errno::EINVAL;
        }
        match advice_nr {
            advice::NORMAL => 0,
            advice::DONTNEED | advice::FREE => {
                let Some(span) = page_span(len) else {
                    return -errno::ENOMEM;
                };
                if span == 0 {
                    return 0;
                }
                if !self.covers(addr, span) {
                    return -errno::ENOMEM;
                }
                let end = addr + span;
                let first = addr.div_ceil(BLOCK) * BLOCK;
                let last = end / BLOCK * BLOCK;
                if first >= last {
                    return mem.zero(addr, span as usize).map_or(-errno::ENOMEM, |()| 0);
                }
                let edges = [(addr, first), (last, end)];
                for (a, b) in edges {
                    if a < b && mem.zero(a, (b - a) as usize).is_none() {
                        return -errno::ENOMEM;
                    }
                }
                mem.release(first, last - first);
                0
            }
            _ => -errno::EINVAL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    const HIGH: (u64, u64) = (0x4020_0000, 0x8000_0000);
    const LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
    const WIN: (u64, u64) = (0x1_0000_0000, 0x6F_0000_0000);

    fn two_ranges() -> Heap {
        Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(HIGH.0))
            .and_then(|h| h.with_other_range(LOW))
            .expect("two ranges")
    }

    #[test]
    fn a_heap_has_its_two_ranges_higher_first_whichever_it_was_made_in() {
        assert_eq!(two_ranges().program_ranges(), [HIGH, LOW]);
        let low = Heap::split(0x60_0000, LOW.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(LOW.0))
            .and_then(|h| h.with_other_range(HIGH))
            .expect("made low");
        assert_eq!(low.program_ranges(), [HIGH, LOW]);
        let one = Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1).unwrap();
        assert_eq!(one.program_ranges(), [(0x4040_0000, HIGH.1), (0, 0)]);
    }

    #[test]
    fn a_second_range_that_meets_the_first_or_the_window_is_refused() {
        let base = Heap::split(0x4040_0000, HIGH.1, WIN.0, WIN.1)
            .and_then(|h| h.with_floor(HIGH.0))
            .unwrap();
        for bad in [
            (0x4000_0000, 0x4040_0000),
            (0x20_0000, 0x20_0000),
            (0x20_0001, 0x4000_0000),
            (0x20_0000, WIN.0 + 0x1000),
        ] {
            assert!(base.clone().with_other_range(bad).is_none(), "{bad:x?}");
        }
    }

    #[test]
    fn a_restart_moves_to_the_other_range_and_keeps_both() {
        let heap = two_ranges();
        let low = heap.restart_in(0x60_0000, LOW).expect("low");
        assert_eq!(low.program_range(), LOW);
        assert_eq!(low.program_ranges(), [HIGH, LOW]);
        let back = low.restart_in(0x4040_0000, HIGH).expect("high again");
        assert_eq!(back.program_range(), HIGH);
        // The break must start inside the range, and the range must be one the space has.
        assert!(heap.restart_in(LOW.1, LOW).is_none());
        assert!(heap.restart_in(0x60_0000, (0x1000, 0x10_0000)).is_none());
        // A plain restart stays where it was.
        assert_eq!(low.restart(0x80_0000).unwrap().program_range(), LOW);
    }

    /// A memory over a vector, which records what is released.
    struct Mem {
        align: bool,
        base: u64,
        bytes: Vec<u8>,
        released: Vec<(u64, u64)>,
    }

    impl Memory for Mem {
        fn align_large_mappings(&self) -> bool {
            self.align
        }

        fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
            let at = addr.checked_sub(self.base)? as usize;
            self.bytes.get(at..at.checked_add(len)?)
        }
        fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
            let at = addr.checked_sub(self.base)? as usize;
            self.bytes.get_mut(at..at.checked_add(len)?)
        }
        fn release(&mut self, addr: u64, len: u64) {
            self.released.push((addr, len));
            let _ = self.zero(addr, len as usize);
        }
    }

    const BASE: u64 = 0x20_0000;
    const SIZE: u64 = 64 << 20;

    fn arena() -> (Heap, Mem) {
        let heap = Heap::new(BASE, BASE + SIZE).expect("aligned arena");
        let mem = Mem {
            align: false,
            base: BASE,
            bytes: std::vec![0xAB; SIZE as usize],
            released: Vec::new(),
        };
        (heap, mem)
    }

    fn anon() -> u64 {
        map::PRIVATE | map::ANONYMOUS
    }

    #[test]
    fn compact_alignment_starts_at_half_a_block() {
        let (mut heap, mut mem) = arena();
        mem.align = true;
        let top = BASE + SIZE;
        let half = BLOCK / 2;
        assert_eq!(heap.mmap(&mut mem, 0, half, 3, anon()), Ok(top - BLOCK));
        let small = half - PAGE;
        assert_eq!(heap.mmap(&mut mem, 0, small, 3, anon()), Ok(top - small));
    }

    #[test]
    fn compact_alignment_keeps_the_highest_gap_when_rounding_would_overlap() {
        let (mut heap, mut mem) = arena();
        mem.align = true;
        let top = BASE + SIZE;
        let len = BLOCK + PAGE;
        let aligned = top - 2 * BLOCK;
        assert_eq!(heap.mmap(&mut mem, 0, len, 3, anon()), Ok(aligned));
        assert_eq!(heap.munmap(&mut mem, aligned, len), 0);
        let fixed = anon() | map::FIXED;
        assert_eq!(heap.mmap(&mut mem, aligned, PAGE, 3, fixed), Ok(aligned));
        mem.bytes_mut(aligned, 1).unwrap()[0] = 7;
        assert_eq!(heap.mmap(&mut mem, 0, len, 3, anon()), Ok(top - len));
        assert_eq!(mem.bytes(aligned, 1).unwrap(), &[7]);
    }

    #[test]
    fn an_address_space_must_be_page_aligned_and_ordered() {
        assert!(Heap::new(BASE + 1, BASE + SIZE).is_none());
        assert!(Heap::new(BASE + SIZE, BASE).is_none());
        assert!(Heap::new(BASE, BASE + SIZE).is_some());
        assert!(Heap::split(BASE, BASE + SIZE, BASE + SIZE, BASE + 2 * SIZE).is_some());
        assert!(
            Heap::split(BASE, BASE + SIZE, BASE + PAGE, BASE + 2 * SIZE).is_none(),
            "a window that overlaps the break"
        );
        assert!(
            Heap::new(BASE, BASE + SIZE)
                .unwrap()
                .with_stack(PAGE, 0)
                .is_none()
        );
    }

    #[test]
    fn a_new_mapping_is_zero_even_over_old_bytes() {
        let (mut heap, mut mem) = arena();
        let at = heap
            .mmap(&mut mem, 0, 3 * PAGE, prot::READ | prot::WRITE, anon())
            .unwrap();
        assert_eq!(at, BASE + SIZE - 3 * PAGE);
        assert!(
            mem.bytes(at, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert_eq!(mem.bytes(at - 1, 1).unwrap(), &[0xAB]);
    }

    #[test]
    fn mmap_refuses_what_is_not_supported_with_its_own_error() {
        let (mut heap, mut mem) = arena();
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::FIXED | anon()),
            Err(errno::ENOMEM),
            "a fixed address outside the window"
        );
        assert_eq!(heap.mmap(&mut mem, 0, PAGE, 8, anon()), Err(errno::EINVAL));
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::SHARED | anon()),
            Err(errno::ENOSYS)
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::PRIVATE),
            Err(errno::ENODEV)
        );
        assert_eq!(heap.mmap(&mut mem, 0, 0, 3, anon()), Err(errno::EINVAL));
        assert_eq!(
            heap.mmap(&mut mem, 0, SIZE + PAGE, 3, anon()),
            Err(errno::ENOMEM)
        );
    }

    #[test]
    fn a_fixed_mapping_is_zeroed_and_replaces_what_was_there() {
        let (mut heap, mut mem) = arena();
        let at = BASE + 16 * PAGE;
        mem.bytes_mut(at, 1).unwrap()[0] = 9;
        assert_eq!(
            heap.mmap(&mut mem, at, 2 * PAGE, 5, map::FIXED | anon()),
            Ok(at)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[0], "zeroed");
        mem.bytes_mut(at, 1).unwrap()[0] = 9;
        assert_eq!(
            heap.mmap(&mut mem, at, PAGE, 3, map::FIXED_NOREPLACE | anon()),
            Err(errno::EEXIST)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[9], "and nothing was changed");
        assert_eq!(
            heap.mmap(&mut mem, at, PAGE, 3, map::FIXED | anon()),
            Ok(at)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[0], "FIXED replaces");
        assert_eq!(heap.count, 2, "distinct protections keep separate spans");
        assert_eq!(heap.prot_at(at), Some(3));
        assert_eq!(heap.prot_at(at + PAGE), Some(5));
        assert!(heap.covers(at, 2 * PAGE));
    }

    #[test]
    fn every_protection_is_accepted_and_none_is_refused_as_unsupported() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, PAGE, 0, anon()).unwrap();
        assert_eq!(heap.prot_at(at), Some(0));
        for p in 0..=7 {
            assert_eq!(heap.mprotect(&mut mem, at, PAGE, p), 0);
            assert_eq!(heap.prot_at(at), Some(p as u8));
        }
        assert_eq!(heap.mprotect(&mut mem, at, PAGE, 8), -errno::EINVAL);
    }

    #[test]
    fn the_loaded_segments_below_the_base_take_mprotect_and_munmap() {
        let (heap, mut mem) = arena();
        let mut heap = heap.with_floor(BASE - 8 * PAGE).unwrap();
        assert_eq!(
            heap.mprotect(&mut mem, BASE - 4 * PAGE, 2 * PAGE, prot::READ),
            0
        );
        assert_eq!(heap.prot_at(BASE - 4 * PAGE), Some(prot::READ as u8));
        assert_eq!(heap.munmap(&mut mem, BASE - 4 * PAGE, 2 * PAGE), 0);
        assert!(heap.covers(BASE - 4 * PAGE, PAGE), "and they stay mapped");
        assert!(heap.with_floor(BASE + PAGE).is_none());
    }

    #[test]
    fn munmap_frees_pages_and_the_next_mapping_reuses_them_zeroed() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        mem.bytes_mut(a, 1).unwrap()[0] = 7;
        assert_eq!(heap.munmap(&mut mem, a, PAGE), 0);
        assert!(!heap.covers(a, 1));
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, b);
        assert_eq!(mem.bytes(b, 1).unwrap(), &[0]);
    }

    #[test]
    fn munmap_in_the_middle_splits_a_span() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 3 * PAGE, 3, anon()).unwrap();
        assert_eq!(heap.munmap(&mut mem, a + PAGE, PAGE), 0);
        assert_eq!(heap.count, 2);
        assert!(heap.covers(a, PAGE) && heap.covers(a + 2 * PAGE, PAGE));
        assert!(!heap.covers(a + PAGE, PAGE));
        assert!(!heap.covers(a, 3 * PAGE));
    }

    fn fill(mem: &mut Mem, at: u64, len: u64) {
        for (i, b) in mem
            .bytes_mut(at, len as usize)
            .unwrap()
            .iter_mut()
            .enumerate()
        {
            *b = (i % 251) as u8;
        }
    }

    fn filled(mem: &Mem, at: u64, len: u64) -> bool {
        mem.bytes(at, len as usize)
            .unwrap()
            .iter()
            .enumerate()
            .all(|(i, b)| *b == (i % 251) as u8)
    }

    #[test]
    fn mremap_shrinks_in_place_and_gives_back_the_tail() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 4 * PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mremap(&mut mem, at, 4 * PAGE, PAGE, 0), Ok(at));
        assert!(heap.covers(at, PAGE));
        assert!(
            !heap.covers(at + PAGE, PAGE),
            "the tail is no longer mapped"
        );
    }

    #[test]
    fn mremap_grows_in_place_when_the_pages_after_are_free() {
        let (mut heap, mut mem) = arena();
        let below = heap.mmap(&mut mem, 0, 4 * PAGE, 3, anon()).unwrap();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        assert_eq!(at + 2 * PAGE, below, "placed from the top down");
        heap.munmap(&mut mem, below, 4 * PAGE);
        fill(&mut mem, at, 2 * PAGE);
        mem.bytes_mut(below, 1).unwrap()[0] = 0xEE;
        assert_eq!(heap.mremap(&mut mem, at, 2 * PAGE, 5 * PAGE, 0), Ok(at));
        assert!(filled(&mem, at, 2 * PAGE), "the bytes stay");
        assert!(
            mem.bytes(at + 2 * PAGE, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0),
            "the new pages are zero"
        );
        assert!(heap.covers(at, 5 * PAGE));
    }

    #[test]
    fn mremap_moves_with_its_bytes_only_when_it_may() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        // The first mapping is at the top of the window, so it cannot grow where it is.
        fill(&mut mem, at, 2 * PAGE);
        assert_eq!(
            heap.mremap(&mut mem, at, 2 * PAGE, 8 * PAGE, 0),
            Err(errno::ENOMEM),
            "no room after it, and not allowed to move"
        );
        assert!(filled(&mem, at, 2 * PAGE), "a refusal changes nothing");
        let moved = heap
            .mremap(&mut mem, at, 2 * PAGE, 8 * PAGE, remap::MAYMOVE)
            .unwrap();
        assert_ne!(moved, at);
        assert!(filled(&mem, moved, 2 * PAGE), "the bytes moved with it");
        assert!(
            mem.bytes(moved + 2 * PAGE, (6 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert!(heap.covers(moved, 8 * PAGE));
        assert!(!heap.covers(at, PAGE), "the old range is no longer mapped");
    }

    #[test]
    fn mremap_refuses_what_linux_refuses_and_what_is_not_supported() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        let mut call = |addr, old, new, flags| heap.mremap(&mut mem, addr, old, new, flags);
        assert_eq!(
            call(at + 1, PAGE, 2 * PAGE, 0),
            Err(errno::EINVAL),
            "misaligned"
        );
        assert_eq!(call(at, PAGE, 0, 0), Err(errno::EINVAL), "no new length");
        assert_eq!(call(at, 0, PAGE, 1), Err(errno::EINVAL), "a shared copy");
        assert_eq!(
            call(at, PAGE, 2 * PAGE, 8),
            Err(errno::EINVAL),
            "an unknown flag"
        );
        assert_eq!(
            call(at, PAGE, 2 * PAGE, 3),
            Err(errno::ENOSYS),
            "MREMAP_FIXED"
        );
        assert_eq!(
            call(at, PAGE, PAGE, 5),
            Err(errno::ENOSYS),
            "MREMAP_DONTUNMAP"
        );
        assert_eq!(
            call(at, 3 * PAGE, 4 * PAGE, 1),
            Err(errno::EFAULT),
            "past the mapping"
        );
        assert_eq!(
            call(BASE, PAGE, 2 * PAGE, 1),
            Err(errno::EFAULT),
            "outside the window"
        );
        assert_eq!(
            call(at, u64::MAX, PAGE, 1),
            Err(errno::EINVAL),
            "a length that overflows"
        );
    }

    #[test]
    fn munmap_refuses_a_misaligned_address_and_a_range_outside_the_window() {
        let (mut heap, mut mem) = arena();
        assert_eq!(heap.munmap(&mut mem, BASE + 1, PAGE), -errno::EINVAL);
        assert_eq!(heap.munmap(&mut mem, BASE - PAGE, PAGE), -errno::EINVAL);
        assert_eq!(heap.munmap(&mut mem, BASE, u64::MAX), -errno::EINVAL);
    }

    #[test]
    fn a_block_nothing_maps_goes_back_to_the_memory() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 2 * BLOCK, 3, anon()).unwrap();
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a % BLOCK, 0, "the window's top is a block boundary");
        assert_eq!(heap.munmap(&mut mem, a, BLOCK + PAGE), 0);
        assert_eq!(
            mem.released,
            [(a, BLOCK)],
            "the second block still holds a page"
        );
        assert_eq!(heap.munmap(&mut mem, a + BLOCK + PAGE, BLOCK - PAGE), 0);
        assert_eq!(mem.released.last(), Some(&(a + BLOCK, BLOCK)));
        let _ = b;
    }

    #[test]
    fn brk_grows_zeroed_and_shrinks_and_refuses_what_it_cannot_give() {
        let (mut heap, mut mem) = arena();
        assert_eq!(heap.brk(&mut mem, 0), BASE);
        assert_eq!(heap.brk(&mut mem, BASE + 2 * PAGE + 5), BASE + 2 * PAGE + 5);
        assert!(
            mem.bytes(BASE, (3 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert!(heap.covers(BASE, 3 * PAGE));
        assert_eq!(heap.brk(&mut mem, BASE - PAGE), BASE + 2 * PAGE + 5);
        assert_eq!(heap.brk(&mut mem, BASE + SIZE + PAGE), BASE + 2 * PAGE + 5);
        assert_eq!(heap.brk(&mut mem, BASE), BASE);
        assert!(!heap.covers(BASE, 1));
    }

    #[test]
    fn brk_does_not_grow_over_a_mapping() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, BASE + SIZE - PAGE);
        assert_eq!(heap.brk(&mut mem, BASE + PAGE), BASE + PAGE);
        assert_eq!(heap.brk(&mut mem, a + PAGE), BASE + PAGE);
    }

    #[test]
    fn a_split_space_keeps_the_break_and_the_mappings_apart() {
        let lo = BASE + SIZE;
        let mut heap = Heap::split(BASE, BASE + SIZE, lo, lo + SIZE)
            .unwrap()
            .with_stack(lo + 2 * SIZE, lo + 2 * SIZE + BLOCK)
            .unwrap();
        let mut mem = Mem {
            align: false,
            base: BASE,
            bytes: std::vec![0; (3 * SIZE + BLOCK) as usize],
            released: Vec::new(),
        };
        assert_eq!(
            heap.brk(&mut mem, BASE + SIZE),
            BASE + SIZE,
            "the whole break"
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, anon()),
            Ok(lo + SIZE - PAGE)
        );
        assert_eq!(
            heap.mmap(&mut mem, BASE + SIZE - PAGE, PAGE, 3, map::FIXED | anon()),
            Err(errno::ENOMEM),
            "a fixed mapping stays in the window"
        );
        assert!(heap.covers(lo + 2 * SIZE + 5, 8), "the stack is mapped");
        #[cfg(feature = "counts")]
        {
            use crate::pool::Origin;
            assert_eq!(heap.fault_origin(BASE), Origin::Break);
            assert_eq!(heap.fault_origin(lo + 2 * SIZE), Origin::Stack);
            assert_eq!(heap.fault_origin(lo + SIZE - 1), Origin::SmallMapping);
        }
        assert!(!heap.covers(lo + 2 * SIZE - 1, 2), "below it is not");
    }

    #[test]
    fn madvise_releases_whole_blocks_zeroes_the_edges_and_keeps_the_mapping() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, 3 * BLOCK, 3, anon()).unwrap();
        mem.bytes_mut(a, (3 * BLOCK) as usize).unwrap().fill(1);
        let from = a + BLOCK - PAGE;
        assert_eq!(
            heap.madvise(&mut mem, from, BLOCK + 2 * PAGE, advice::DONTNEED),
            0
        );
        assert_eq!(mem.released, [(a + BLOCK, BLOCK)]);
        assert!(
            mem.bytes(from, (BLOCK + 2 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        assert_eq!(mem.bytes(from - 1, 1).unwrap(), &[1]);
        assert_eq!(mem.bytes(a + 2 * BLOCK + PAGE, 1).unwrap(), &[1]);
        assert!(heap.covers(a, 3 * BLOCK));
        assert_eq!(heap.madvise(&mut mem, a, PAGE, 99), -errno::EINVAL);
        assert_eq!(heap.madvise(&mut mem, a, PAGE, advice::NORMAL), 0);
        assert_eq!(
            heap.madvise(&mut mem, BASE, PAGE, advice::DONTNEED),
            -errno::ENOMEM
        );
    }

    #[test]
    fn a_huge_length_is_an_errno_and_not_a_panic() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mprotect(&mut mem, a, u64::MAX, 3), -errno::ENOMEM);
        assert_eq!(heap.munmap(&mut mem, a, u64::MAX), -errno::EINVAL);
        assert_eq!(
            heap.mmap(&mut mem, 0, u64::MAX, 3, anon()),
            Err(errno::ENOMEM)
        );
        assert_eq!(
            heap.madvise(&mut mem, a, u64::MAX, advice::DONTNEED),
            -errno::ENOMEM
        );
        assert!(!heap.covers(a, u64::MAX));
    }

    #[test]
    fn mprotect_checks_the_range_is_mapped() {
        let (mut heap, mut mem) = arena();
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(
            heap.mprotect(&mut mem, a, PAGE, prot::READ | prot::WRITE),
            0
        );
        assert_eq!(heap.mprotect(&mut mem, a + 1, PAGE, 3), -errno::EINVAL);
        assert_eq!(heap.mprotect(&mut mem, a - PAGE, PAGE, 3), -errno::ENOMEM);
        assert_eq!(
            heap.mprotect(&mut mem, BASE + SIZE, PAGE, 3),
            -errno::ENOMEM
        );
    }

    /// A record copied over one with more spans behaves as its source, and the spans
    /// left past its count are never seen.
    #[test]
    fn a_copy_over_a_larger_record_behaves_as_its_source() {
        let (mut big, mut mem) = arena();
        for i in 0..40u64 {
            big.take_at(&mut mem, BASE + 4 * i * PAGE, 3 * PAGE, false)
                .unwrap();
        }
        let (mut small, _) = arena();
        small.take_at(&mut mem, BASE, PAGE, false).unwrap();
        let brk = small.brk(&mut mem, small.base + 5 * PAGE);
        big.copy_from(&small);
        assert_eq!(big.count, 1);
        assert!(big.covers(BASE, PAGE));
        assert!(
            !big.covers(BASE + 4 * PAGE, PAGE),
            "a span of the old record is gone"
        );
        assert_eq!(big.brk(&mut mem, 0), brk, "the break is the source's");
        assert_eq!(big.program_ranges(), small.program_ranges());
        // Mapping where the old record had spans works, as in the source.
        assert_eq!(
            big.take_at(&mut mem, BASE + 4 * PAGE, 3 * PAGE, false)
                .map(|_| ()),
            Ok(())
        );
        assert_eq!(big.count, 2);
    }

    #[test]
    fn too_many_spans_is_enomem_and_changes_nothing() {
        let (mut heap, mut mem) = arena();
        for i in 0..MAX_SPANS as u64 {
            heap.take_at(&mut mem, BASE + 4 * i * PAGE, 3 * PAGE, false)
                .unwrap();
        }
        assert_eq!(heap.count, MAX_SPANS);
        assert_eq!(
            heap.munmap(&mut mem, BASE + PAGE, PAGE),
            -errno::ENOMEM,
            "a split needs one more span"
        );
        assert!(heap.covers(BASE, 3 * PAGE), "and nothing changed");
        assert_eq!(heap.mmap(&mut mem, 0, PAGE, 3, anon()), Err(errno::ENOMEM));
        assert_eq!(
            heap.munmap(&mut mem, BASE, 3 * PAGE),
            0,
            "a whole span goes"
        );
        assert_eq!(heap.count, MAX_SPANS - 1);
    }
}
