//! The program's address space (poet-vm): its loaded segments, its break, its
//! anonymous mappings and its stack, answered by the sentry with no host call.
//!
//! The break grows up from `base` to `brk_limit`. Mappings are spans of 4 KiB pages in the window
//! `[lo, hi)`, placed from the top down, or where `MAP_FIXED` asks. The stack is a range of its
//! own. What backs a page is the memory's concern (`Memory`): a mapping costs nothing until it is
//! touched, a page mapped again is zeroed through `Memory::zero`, and a 2 MiB block that nothing
//! maps any more is given to `Memory::release`, so the pool can take it back.

mod ops;
mod spans;
#[cfg(test)]
mod tests;

use crate::Memory;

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

    /// Whether every byte of `[addr, addr + len)` is mapped: a loaded segment or what
    /// [`Heap::covers`] covers.
    pub fn maps(&self, addr: u64, len: u64) -> bool {
        self.in_loaded(addr, len) || self.covers(addr, len)
    }
}
