//! The program's address space (belljar ADR 0010, ADR 0029): its loaded segments, its break, its
//! anonymous mappings and its stack, answered by the sentry with no host call.
//!
//! The break grows up from `base` to `brk_limit`. Mappings are spans of 4 KiB pages in the window
//! `[lo, hi)`, placed from the top down, or where `MAP_FIXED` asks. The stack is a range of its
//! own. What backs a page is the memory's concern (`Memory`): a mapping costs nothing until it is
//! touched, a page mapped again is zeroed through `Memory::zero`, and a 2 MiB block that nothing
//! maps any more is given to `Memory::release`, so the pool can take it back (ADR 0029).

use crate::Memory;
use crate::errno;

/// A page of the guest, as Linux counts it.
pub const PAGE: u64 = 4096;
/// `len` rounded up to whole pages, or `None` when that overflows: a length from the program is
/// untrusted, and an overflow must be an errno, never a panic.
fn page_span(len: u64) -> Option<u64> {
    Some(len.checked_add(PAGE - 1)? / PAGE * PAGE)
}

pub use crate::pool::BLOCK;

/// The most spans a program's mappings take. Neighbouring spans are merged, so a program's
/// libraries, arenas and thread stacks take a few each; past it, `mmap` is `ENOMEM`.
pub const MAX_SPANS: usize = 512;

/// `mmap` protection bits, as Linux has them.
pub mod prot {
    /// Read.
    pub const READ: u64 = 1;
    /// Write.
    pub const WRITE: u64 = 2;
    /// Run.
    pub const EXEC: u64 = 4;
    /// Every protection a mapping may ask for. Each is accepted and none is enforced: the program's
    /// memory is readable, writable and runnable by the program whatever it asks (ADR 0027).
    pub const ALL: u64 = READ | WRITE | EXEC;
}
/// `mmap` flags.
pub mod map {
    /// Shared with other processes: refused for anonymous memory; a read-only file mapping may
    /// be shared, as its pages never change (ADR 0026).
    pub const SHARED: u64 = 0x01;
    /// A private copy.
    pub const PRIVATE: u64 = 0x02;
    /// At the address given, replacing what was there (ADR 0027).
    pub const FIXED: u64 = 0x10;
    /// At the address given, only if nothing is there: `EEXIST` otherwise.
    pub const FIXED_NOREPLACE: u64 = 0x10_0000;
    /// Not backed by a file; without it, the mapping is of a file (ADR 0026).
    pub const ANONYMOUS: u64 = 0x20;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: u64,
    end: u64,
}

/// The program's address space: where its break, its mappings and its stack are.
#[derive(Clone)]
pub struct Heap {
    /// The program's memory starts here: its loaded segments are in `[floor, base)` (ADR 0027).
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
    count: usize,
    /// The other place a program's segments and break may be, `[start, end)`, such as the low one
    /// for a program linked below the sentry's block (ADR 0045): the current one is `[floor,
    /// brk_limit)`. Both are below 4 GiB, so it takes 8 bytes. `(0, 0)` is none.
    other: (u32, u32),
}

impl Heap {
    /// An address space with nothing in it: every call that needs memory is `ENOMEM`.
    pub const EMPTY: Heap = Heap {
        floor: 0,
        base: 0,
        brk: 0,
        brk_limit: 0,
        lo: 0,
        hi: 0,
        stack: Span { start: 0, end: 0 },
        spans: [Span { start: 0, end: 0 }; MAX_SPANS],
        count: 0,
        other: (0, 0),
    };

    /// Makes this record equal to `src`, copying only the spans `src` uses (ADR 0077). The spans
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
        self.count = src.count;
        self.other = src.other;
    }

    /// An address space whose break and mappings share `[base, limit)`: the break grows up from
    /// `base`, mappings come down from `limit`. Both ends 4 KiB aligned, `base < limit`.
    pub fn new(base: u64, limit: u64) -> Option<Heap> {
        Heap::split(base, limit, base, limit)
    }

    /// An address space whose break grows in `[base, brk_limit)` and whose mappings are in the
    /// window `[lo, hi)`, above it (ADR 0029). Every bound 4 KiB aligned.
    pub fn split(base: u64, brk_limit: u64, lo: u64, hi: u64) -> Option<Heap> {
        let aligned = [base, brk_limit, lo, hi].iter().all(|v| v % PAGE == 0);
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

    /// The same address space with the program's loaded segments in `[floor, base)` (ADR 0027):
    /// `mprotect` and `munmap` there answer 0 and change nothing.
    pub fn with_floor(mut self, floor: u64) -> Option<Heap> {
        if floor > self.base || floor % PAGE != 0 {
            return None;
        }
        self.floor = floor;
        Some(self)
    }

    /// The same address space with the stack at `[start, end)`, which is always mapped (ADR 0029).
    pub fn with_stack(mut self, start: u64, end: u64) -> Option<Heap> {
        if start >= end || start % PAGE != 0 || end % PAGE != 0 {
            return None;
        }
        self.stack = Span { start, end };
        Some(self)
    }

    /// The memory a program's segments may take: from the floor to the break's limit (ADR 0032).
    pub fn program_range(&self) -> (u64, u64) {
        (self.floor, self.brk_limit)
    }

    /// The same address space that also allows a program in `other`, a range below the window
    /// that does not meet the current one (ADR 0045). `None` when it is not aligned, empty, above
    /// the window's start or 4 GiB, or meets the current range.
    pub fn with_other_range(mut self, other: (u64, u64)) -> Option<Heap> {
        let current = (self.floor, self.brk_limit);
        let apart = other.1 <= current.0 || current.1 <= other.0;
        let aligned = other.0 % PAGE == 0 && other.1 % PAGE == 0;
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
        self.stack.end
    }

    /// The free 2 MiB block between the mappings' window and the stack, which neither the program
    /// nor any mapping uses, if there is one: `execve` stages its arguments there (ADR 0032).
    pub fn gap(&self) -> Option<u64> {
        let start = self.hi.div_ceil(BLOCK) * BLOCK;
        (self.hi != 0 && start.checked_add(BLOCK)? <= self.stack.start).then_some(start)
    }

    /// Gives up the whole address space, as `execve` does (ADR 0032): every 2 MiB block that held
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
            out(&mut release, s.start, s.end);
        }
        out(&mut release, self.stack.start, self.stack.end);
        self.brk = self.base;
        self.count = 0;
    }

    /// The same address space, empty, with its break starting at `base` (ADR 0032): the window,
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
        if self.stack.end > self.stack.start {
            heap.with_stack(self.stack.start, self.stack.end)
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
            } else if (self.stack.start..self.stack.end).contains(&at) {
                self.stack.end
            } else {
                match self.spans[..self.count]
                    .iter()
                    .find(|s| (s.start..s.end).contains(&at))
                {
                    Some(s) => s.end,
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
            || overlaps(self.stack.start, self.stack.end)
            || self.spans[..self.count]
                .iter()
                .any(|s| overlaps(s.start, s.end))
    }

    /// The highest free range of `len` bytes in the window, above the break where they share it.
    fn find(&self, len: u64) -> Option<u64> {
        let floor = self.lo.max(self.brk_end());
        let mut top = self.hi;
        for s in self.spans[..self.count].iter().rev() {
            if top >= s.end && top - s.end >= len && top - len >= floor {
                return Some(top - len);
            }
            top = top.min(s.start);
        }
        (top >= floor && top - floor >= len).then(|| top - len)
    }

    /// Takes `[start, end)` out of the mappings, splitting a span that holds it. `ENOMEM` when a
    /// split would need more spans than there are, and then nothing changes.
    fn remove(&mut self, start: u64, end: u64) -> Result<(), i64> {
        let splits = self.spans[..self.count]
            .iter()
            .any(|s| s.start < start && s.end > end);
        if splits && self.count == MAX_SPANS {
            return Err(errno::ENOMEM);
        }
        let mut out = 0;
        let mut i = 0;
        let mut tail = None;
        while i < self.count {
            let s = self.spans[i];
            i += 1;
            if s.end <= start || s.start >= end {
                self.spans[out] = s;
                out += 1;
                continue;
            }
            if s.start < start {
                self.spans[out] = Span {
                    start: s.start,
                    end: start,
                };
                out += 1;
            }
            if s.end > end {
                tail = Some((
                    out,
                    Span {
                        start: end,
                        end: s.end,
                    },
                ));
            }
        }
        self.count = out;
        if let Some((at, span)) = tail {
            self.spans.copy_within(at..self.count, at + 1);
            self.spans[at] = span;
            self.count += 1;
        }
        Ok(())
    }

    /// Adds `[start, end)`, which overlaps no span, merging it with the spans it touches.
    fn insert(&mut self, start: u64, end: u64) -> Result<(), i64> {
        let at = self.spans[..self.count].partition_point(|s| s.end <= start);
        let joins_left = at > 0 && self.spans[at - 1].end == start;
        let joins_right = at < self.count && self.spans[at].start == end;
        match (joins_left, joins_right) {
            (true, true) => {
                self.spans[at - 1].end = self.spans[at].end;
                self.spans.copy_within(at + 1..self.count, at);
                self.count -= 1;
            }
            (true, false) => self.spans[at - 1].end = end,
            (false, true) => self.spans[at].start = start,
            (false, false) => {
                if self.count == MAX_SPANS {
                    return Err(errno::ENOMEM);
                }
                self.spans.copy_within(at..self.count, at + 1);
                self.spans[at] = Span { start, end };
                self.count += 1;
            }
        }
        Ok(())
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
                .any(|s| s.start < new_end && old_end < s.end);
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
            return self.take_at(mem, addr, len, flags & map::FIXED != 0);
        }
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        let at = self.find(span).ok_or(errno::ENOMEM)?;
        mem.zero(at, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(at, at + span)?;
        Ok(at)
    }

    /// Maps `len` bytes at `addr`, in the window: with `replace`, over what was there; without
    /// it, `EEXIST` if anything is.
    pub fn take_at(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        replace: bool,
    ) -> Result<u64, i64> {
        if addr % PAGE != 0 || len == 0 {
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
        self.remove(addr, end)?;
        mem.zero(addr, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(addr, end)?;
        Ok(addr)
    }

    /// `munmap`: the range is no longer mapped, and blocks nothing maps go back to the memory.
    pub fn munmap(&mut self, mem: &mut impl Memory, addr: u64, len: u64) -> i64 {
        if addr % PAGE != 0 || len == 0 {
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
        0
    }

    /// `mprotect`: every protection is accepted on mapped memory and none is enforced (ADR 0027).
    pub fn mprotect(&self, addr: u64, len: u64, prot_bits: u64) -> i64 {
        if addr % PAGE != 0 {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if !self.in_loaded(addr, span) && !self.covers(addr, span) {
            return -errno::ENOMEM;
        }
        if prot_bits & !prot::ALL == 0 {
            0
        } else {
            -errno::EINVAL
        }
    }

    /// `madvise`: `DONTNEED` and `FREE` leave the range mapped and reading as zero: its whole
    /// blocks go back to the memory, and the pages at its edges are zeroed (ADR 0029).
    pub fn madvise(&mut self, mem: &mut impl Memory, addr: u64, len: u64, advice_nr: u64) -> i64 {
        if addr % PAGE != 0 {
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
    const LOW: (u64, u64) = (0x20_0000, 0x4000_0000);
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
        base: u64,
        bytes: Vec<u8>,
        released: Vec<(u64, u64)>,
    }

    impl Memory for Mem {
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
        assert_eq!(heap.count, 1, "the replaced range stays one span");
        assert!(heap.covers(at, 2 * PAGE));
    }

    #[test]
    fn every_protection_is_accepted_and_none_is_refused_as_unsupported() {
        let (mut heap, mut mem) = arena();
        let at = heap.mmap(&mut mem, 0, PAGE, 0, anon()).unwrap();
        for p in 0..=7 {
            assert_eq!(heap.mprotect(at, PAGE, p), 0);
        }
        assert_eq!(heap.mprotect(at, PAGE, 8), -errno::EINVAL);
    }

    #[test]
    fn the_loaded_segments_below_the_base_take_mprotect_and_munmap() {
        let (heap, mut mem) = arena();
        let mut heap = heap.with_floor(BASE - 8 * PAGE).unwrap();
        assert_eq!(heap.mprotect(BASE - 4 * PAGE, 2 * PAGE, prot::READ), 0);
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
        assert_eq!(heap.mprotect(a, u64::MAX, 3), -errno::ENOMEM);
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
        assert_eq!(heap.mprotect(a, PAGE, prot::READ | prot::WRITE), 0);
        assert_eq!(heap.mprotect(a + 1, PAGE, 3), -errno::EINVAL);
        assert_eq!(heap.mprotect(a - PAGE, PAGE, 3), -errno::ENOMEM);
        assert_eq!(heap.mprotect(BASE + SIZE, PAGE, 3), -errno::ENOMEM);
    }

    /// ADR 0077: a record copied over one with more spans behaves as its source, and the spans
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
