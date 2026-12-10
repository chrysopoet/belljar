//! The program's heap and anonymous mappings (belljar ADR 0010): a arena of 4 KiB pages inside the
//! program's memory, answered by the sentry with no host call.
//!
//! The arena is `[base, limit)`, both 4 KiB aligned. Its pages are either in use (by the program
//! break or a mapping) or free. A page handed out is zeroed first. A whole 2 MiB block that has
//! stayed free for the hold time, while the world's free memory is above the warm reserve, is
//! given back to the host: `release_due` names it, and the caller asks the host.

use crate::Memory;
use crate::errno;

/// A page of the guest, as Linux counts it.
pub const PAGE: u64 = 4096;
/// `len` rounded up to whole pages, or `None` when that overflows: a length from the program is
/// untrusted, and an overflow must be an errno, never a panic.
fn page_span(len: u64) -> Option<u64> {
    Some(len.checked_add(PAGE - 1)? / PAGE * PAGE)
}

/// The size of a block the host can give back: 2 MiB, as the Hypervisor.framework mapping unit.
pub const BLOCK: u64 = 2 << 20;
/// Pages in a block.
const BLOCK_PAGES: usize = (BLOCK / PAGE) as usize;
/// The most pages an arena holds: the whole 64 MiB region, in 4 KiB pages.
const MAX_PAGES: usize = 16384;
/// The bitmap's words: one bit for each page.
const WORDS: usize = MAX_PAGES / 64;
/// The most 2 MiB blocks an arena holds.
const MAX_BLOCKS: usize = MAX_PAGES / BLOCK_PAGES;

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

/// A range of guest memory the caller gives back to the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    /// The block's address.
    pub addr: u64,
    /// Its length: 2 MiB.
    pub len: u64,
}

/// The arena: which of its pages are in use, and when each block last became free.
pub struct Heap {
    /// The program's memory starts here: its loaded segments are in `[floor, base)` (ADR 0027).
    floor: u64,
    base: u64,
    limit: u64,
    /// The program break, which grows up from `base`.
    brk: u64,
    /// One bit for each page: set when in use.
    used: [u64; WORDS],
    /// For each block: the guest counter when it last became entirely free, or 0 when it has
    /// pages in use or was not free since the arena's start.
    free_since: [u64; MAX_BLOCKS],
    /// For each block: given back to the host, so its next use is a fresh mapping.
    released: [bool; MAX_BLOCKS],
    /// The free memory a world keeps warm, in bytes. Free memory above it is given back.
    reserve: u64,
    /// How long a block stays free before it is given back: 250 ms in ticks.
    hold: u64,
    /// Set when a block became free, and cleared when no block is waiting: a call that frees
    /// nothing costs the sentry no scan of the blocks.
    waiting: bool,
}

impl Heap {
    /// An arena with no pages: every call that needs memory answers `ENOMEM`. A sentry starts with
    /// this until the host gives it an arena with [`Heap::new`].
    pub const EMPTY: Heap = Heap {
        floor: 0,
        base: 0,
        limit: 0,
        brk: 0,
        used: [0; WORDS],
        free_since: [0; MAX_BLOCKS],
        released: [false; MAX_BLOCKS],
        reserve: 0,
        hold: 0,
        waiting: false,
    };

    /// An arena over `[base, limit)`. Gives `None` when the bounds are not 4 KiB aligned, are
    /// reversed, or hold more than the region's pages.
    pub fn new(base: u64, limit: u64, reserve: u64, hold: u64) -> Option<Heap> {
        let aligned = base % PAGE == 0 && limit % PAGE == 0;
        let pages = limit.checked_sub(base)? / PAGE;
        if !aligned || pages > MAX_PAGES as u64 {
            return None;
        }
        Some(Heap {
            floor: base,
            base,
            limit,
            brk: base,
            used: [0; WORDS],
            free_since: [0; MAX_BLOCKS],
            released: [false; MAX_BLOCKS],
            reserve,
            hold,
            waiting: false,
        })
    }

    /// The same arena in a program's memory that starts at `floor`, below the arena: the loaded
    /// segments lie in `[floor, base)`. `mprotect`, `munmap` and `madvise` are answered there too,
    /// with nothing to do, as those pages stay the program's (ADR 0027). `None` when `floor` is
    /// above the arena's base or not on a page.
    pub fn with_floor(mut self, floor: u64) -> Option<Heap> {
        if floor > self.base || floor % PAGE != 0 {
            return None;
        }
        self.floor = floor;
        Some(self)
    }

    /// Whether `[addr, addr + len)` lies below the arena, in the loaded segments.
    fn in_loaded(&self, addr: u64, len: u64) -> bool {
        addr >= self.floor && addr.checked_add(len).is_some_and(|e| e <= self.base)
    }

    fn pages(&self) -> usize {
        ((self.limit - self.base) / PAGE) as usize
    }

    fn is_used(&self, page: usize) -> bool {
        self.used[page / 64] & (1 << (page % 64)) != 0
    }

    fn set(&mut self, page: usize, value: bool) {
        let bit = 1u64 << (page % 64);
        if value {
            self.used[page / 64] |= bit;
        } else {
            self.used[page / 64] &= !bit;
        }
    }

    /// The highest run of `n` free pages, as the index of its first page. Mappings are placed from
    /// the top down, as Linux places them, so the program break, which grows up from the base,
    /// meets no mapping until the arena is nearly full.
    fn find(&self, n: usize) -> Option<usize> {
        let mut run = 0;
        for page in (0..self.pages()).rev() {
            if self.is_used(page) {
                run = 0;
            } else {
                run += 1;
                if run == n {
                    return Some(page);
                }
            }
        }
        None
    }

    /// The pages of `[addr, addr + len)` as indices, or `None` when the range is outside the arena.
    fn range(&self, addr: u64, len: u64) -> Option<(usize, usize)> {
        let end = addr.checked_add(len)?;
        if addr < self.base || end > self.limit {
            return None;
        }
        let first = ((addr - self.base) / PAGE) as usize;
        let last = ((end - self.base).div_ceil(PAGE)) as usize;
        Some((first, last))
    }

    fn blocks_of(first: usize, last: usize) -> core::ops::Range<usize> {
        first / BLOCK_PAGES..last.div_ceil(BLOCK_PAGES)
    }

    /// Zeroes the pages `[first, last)`, then marks them in use. The program sees zero bytes.
    fn take(&mut self, mem: &mut impl Memory, first: usize, last: usize) -> Option<()> {
        let addr = self.base + first as u64 * PAGE;
        let len = (last - first) * PAGE as usize;
        mem.zero(addr, len)?;
        for page in first..last {
            self.set(page, true);
        }
        for block in Self::blocks_of(first, last) {
            self.free_since[block] = 0;
            self.released[block] = false;
        }
        Some(())
    }

    /// Frees the pages `[first, last)`, and notes the blocks that became entirely free.
    fn free(&mut self, first: usize, last: usize, now: u64) {
        for page in first..last {
            self.set(page, false);
        }
        for block in Self::blocks_of(first, last) {
            let start = block * BLOCK_PAGES;
            if (start..start + BLOCK_PAGES).all(|p| !self.is_used(p)) && self.free_since[block] == 0
            {
                // A tick of 0 is no tick; a block free since the start counts as one tick later.
                self.free_since[block] = now.max(1);
                self.waiting = true;
            }
        }
    }

    /// `brk`: moves the program break to `addr`, or reports the current break when `addr` is 0 or
    /// cannot be given. A break never goes below the arena's base, nor above its limit.
    pub fn brk(&mut self, mem: &mut impl Memory, addr: u64, now: u64) -> u64 {
        if addr == 0 || addr < self.base || addr > self.limit {
            return self.brk;
        }
        let new_end = addr.div_ceil(PAGE) * PAGE;
        let old_end = self.brk.div_ceil(PAGE) * PAGE;
        if new_end > old_end {
            let first = ((old_end - self.base) / PAGE) as usize;
            let last = ((new_end - self.base) / PAGE) as usize;
            if (first..last).any(|p| self.is_used(p)) {
                return self.brk;
            }
            if self.take(mem, first, last).is_none() {
                return self.brk;
            }
        } else if new_end < old_end {
            let first = ((new_end - self.base) / PAGE) as usize;
            let last = ((old_end - self.base) / PAGE) as usize;
            self.free(first, last, now);
        }
        self.brk = addr;
        self.brk
    }

    /// `mmap` of anonymous private memory, zeroed: at `addr` with `FIXED` or `FIXED_NOREPLACE`,
    /// else the highest free run of pages (a hint address is not used). Any protection of
    /// [`prot::ALL`] is accepted and none is enforced (ADR 0027). Gives the address or the error.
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
        let n = page_span(len).ok_or(errno::ENOMEM)?.div_ceil(PAGE) as usize;
        let first = self.find(n).ok_or(errno::ENOMEM)?;
        self.take(mem, first, first + n).ok_or(errno::ENOMEM)?;
        Ok(self.base + first as u64 * PAGE)
    }

    /// The pages of `[addr, addr + len)`, zeroed and in use. With `replace`, pages already in use
    /// are replaced, as `MAP_FIXED` does; without it, any page in use is `EEXIST`. A range outside
    /// the arena is `ENOMEM`.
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
        let (first, last) = self.range(addr, span).ok_or(errno::ENOMEM)?;
        if !replace && (first..last).any(|p| self.is_used(p)) {
            return Err(errno::EEXIST);
        }
        self.take(mem, first, last).ok_or(errno::ENOMEM)?;
        Ok(addr)
    }

    /// `munmap` of a range of the arena. Unmapped pages in it are fine, as Linux allows.
    pub fn munmap(&mut self, addr: u64, len: u64, now: u64) -> i64 {
        if addr % PAGE != 0 || len == 0 {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if self.in_loaded(addr, span) {
            // The loaded segments' pages are not the arena's: nothing to free.
            return 0;
        }
        let Some((first, last)) = self.range(addr, span) else {
            return -errno::EINVAL;
        };
        self.free(first, last, now);
        0
    }

    /// `mprotect`: answers `0` when the range is inside the arena and the protection is one of
    /// [`prot::ALL`]; it is accepted and not enforced (ADR 0027).
    pub fn mprotect(&self, addr: u64, len: u64, prot_bits: u64) -> i64 {
        if addr % PAGE != 0 {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if self.range(addr, span).is_none() && !self.in_loaded(addr, span) {
            return -errno::ENOMEM;
        }
        if prot_bits & !prot::ALL == 0 {
            0
        } else {
            -errno::EINVAL
        }
    }

    /// `madvise`: `NORMAL` is accepted; `DONTNEED` and `FREE` zero the pages in place, and keep
    /// them mapped, as Linux does for private memory. Any other advice is `EINVAL`.
    pub fn madvise(&mut self, mem: &mut impl Memory, addr: u64, len: u64, advice_nr: u64) -> i64 {
        if addr % PAGE != 0 {
            return -errno::EINVAL;
        }
        match advice_nr {
            advice::NORMAL => 0,
            advice::DONTNEED | advice::FREE => {
                let Some((first, last)) = self.range(addr, page_span(len).unwrap_or(u64::MAX))
                else {
                    return -errno::ENOMEM;
                };
                let start = self.base + first as u64 * PAGE;
                let bytes = (last - first) * PAGE as usize;
                mem.zero(start, bytes).map_or(-errno::ENOMEM, |()| 0)
            }
            _ => -errno::EINVAL,
        }
    }

    /// Free pages that are not given back: the memory a world keeps warm.
    fn warm_free(&self) -> u64 {
        let free = (0..self.pages()).filter(|&p| !self.is_used(p)).count() as u64;
        let released = self.released.iter().filter(|r| **r).count() as u64;
        (free - released * BLOCK_PAGES as u64) * PAGE
    }

    /// The next block to give back at tick `now`, if any: a whole block free for the hold time,
    /// while the warm free memory is above the reserve. Marks it released, so the caller asks the
    /// host once, and the block's next use is a fresh mapping.
    pub fn release_due(&mut self, now: u64) -> Option<Release> {
        if !self.waiting {
            return None;
        }
        let blocks = self.pages() / BLOCK_PAGES;
        let mut waiting = false;
        for block in 0..blocks {
            let since = self.free_since[block];
            if since == 0 || self.released[block] {
                continue;
            }
            waiting = true;
            if now.saturating_sub(since) < self.hold {
                continue;
            }
            let start = block * BLOCK_PAGES;
            if (start..start + BLOCK_PAGES).any(|p| self.is_used(p)) {
                continue;
            }
            if self.warm_free() <= self.reserve {
                return None;
            }
            self.released[block] = true;
            return Some(Release {
                addr: self.base + (start as u64) * PAGE,
                len: BLOCK,
            });
        }
        // Nothing is waiting now. A block that is waiting for the hold, or for the reserve, keeps
        // the flag set, so the next call looks again.
        self.waiting = waiting;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program's memory of `len` bytes at 0x1000.
    struct Mem {
        base: u64,
        bytes: std::vec::Vec<u8>,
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
    }

    const BASE: u64 = 0x10_0000;
    const SIZE: u64 = 64 << 20;
    /// The top block of the arena: where the first mapping goes.
    const TOP: u64 = BASE + SIZE - BLOCK;

    fn arena(reserve: u64, hold: u64) -> (Heap, Mem) {
        let heap = Heap::new(BASE, BASE + SIZE, reserve, hold).expect("aligned arena");
        let mem = Mem {
            base: BASE,
            bytes: std::vec![0xAB; SIZE as usize],
        };
        (heap, mem)
    }

    fn anon() -> u64 {
        map::PRIVATE | map::ANONYMOUS
    }

    #[test]
    fn an_arena_must_be_page_aligned_and_fit_the_region() {
        assert!(Heap::new(BASE + 1, BASE + SIZE, 0, 0).is_none());
        assert!(Heap::new(BASE, BASE + SIZE + PAGE, 0, 0).is_none());
        assert!(Heap::new(BASE + SIZE, BASE, 0, 0).is_none());
        assert!(Heap::new(BASE, BASE + SIZE, 0, 0).is_some());
    }

    #[test]
    fn a_new_mapping_is_zero_even_over_old_bytes() {
        let (mut heap, mut mem) = arena(0, 0);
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
        // The bytes before it were not touched.
        assert_eq!(mem.bytes(at - 1, 1).unwrap(), &[0xAB]);
    }

    #[test]
    fn mmap_refuses_what_is_not_supported_with_its_own_error() {
        let (mut heap, mut mem) = arena(0, 0);
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 3, map::FIXED | anon()),
            Err(errno::ENOMEM),
            "a fixed address outside the arena"
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, PAGE, 8, anon()),
            Err(errno::EINVAL),
            "a protection Linux does not have"
        );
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
    fn a_fixed_mapping_takes_its_pages_zeroed_and_replaces_what_was_there() {
        let (mut heap, mut mem) = arena(0, 0);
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
            Err(errno::EEXIST),
            "NOREPLACE over pages in use"
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[9], "and nothing was changed");
        assert_eq!(
            heap.mmap(&mut mem, at, PAGE, 3, map::FIXED | anon()),
            Ok(at)
        );
        assert_eq!(mem.bytes(at, 1).unwrap(), &[0], "FIXED replaces");
        assert_eq!(
            heap.mmap(&mut mem, at + 1, PAGE, 3, map::FIXED | anon()),
            Err(errno::EINVAL),
            "a fixed address off a page"
        );
        // A later mapping does not take the fixed pages.
        let free = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert!(free >= at + 2 * PAGE || free + PAGE <= at);
    }

    #[test]
    fn every_protection_is_accepted_and_none_is_refused_as_unsupported() {
        let (mut heap, mut mem) = arena(0, 0);
        for p in [0, prot::READ, prot::READ | prot::EXEC, prot::ALL] {
            let at = heap.mmap(&mut mem, 0, PAGE, p, anon()).expect("accepted");
            assert_eq!(heap.mprotect(at, PAGE, p), 0);
        }
        assert_eq!(heap.mprotect(BASE, PAGE, 8), -errno::EINVAL);
    }

    #[test]
    fn the_loaded_segments_below_the_arena_take_mprotect_and_munmap() {
        let (heap, _mem) = arena(0, 0);
        assert!(
            heap.with_floor(BASE + PAGE).is_none(),
            "a floor above the base"
        );
        let (heap, _mem) = arena(0, 0);
        let mut heap = heap.with_floor(BASE - 16 * PAGE).expect("a floor below");
        assert_eq!(heap.mprotect(BASE - 4 * PAGE, 2 * PAGE, prot::READ), 0);
        assert_eq!(heap.munmap(BASE - 4 * PAGE, 2 * PAGE, 1), 0);
        assert_eq!(
            heap.mprotect(BASE - 17 * PAGE, PAGE, prot::READ),
            -errno::ENOMEM
        );
    }

    #[test]
    fn munmap_frees_pages_and_the_next_mapping_reuses_them_zeroed() {
        let (mut heap, mut mem) = arena(0, 0);
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        mem.bytes_mut(a, 1).unwrap()[0] = 7;
        assert_eq!(heap.munmap(a, PAGE, 2), 0);
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, b);
        assert_eq!(mem.bytes(b, 1).unwrap(), &[0]);
    }

    #[test]
    fn munmap_refuses_a_misaligned_address_and_a_range_outside_the_arena() {
        let (mut heap, _mem) = arena(0, 0);
        assert_eq!(heap.munmap(BASE + 1, PAGE, 1), -errno::EINVAL);
        assert_eq!(heap.munmap(BASE - PAGE, PAGE, 1), -errno::EINVAL);
    }

    #[test]
    fn brk_grows_zeroed_and_shrinks_and_refuses_what_it_cannot_give() {
        let (mut heap, mut mem) = arena(0, 0);
        assert_eq!(heap.brk(&mut mem, 0, 1), BASE);
        assert_eq!(
            heap.brk(&mut mem, BASE + 2 * PAGE + 5, 1),
            BASE + 2 * PAGE + 5
        );
        assert!(
            mem.bytes(BASE, (2 * PAGE) as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        // Below the base, and above the limit, the break stays where it was.
        assert_eq!(heap.brk(&mut mem, BASE - PAGE, 1), BASE + 2 * PAGE + 5);
        assert_eq!(
            heap.brk(&mut mem, BASE + SIZE + PAGE, 1),
            BASE + 2 * PAGE + 5
        );
        // Shrinking frees the pages, which a mapping then takes.
        assert_eq!(heap.brk(&mut mem, BASE, 1), BASE);
        // Mappings are placed from the top: the freed pages at the base are not the first choice.
        assert_eq!(
            heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()),
            Ok(BASE + SIZE - 2 * PAGE)
        );
    }

    #[test]
    fn brk_does_not_grow_over_a_mapping() {
        let (mut heap, mut mem) = arena(0, 0);
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(a, BASE + SIZE - PAGE);
        // The break grows over the free pages below the mapping, and not over the mapping.
        assert_eq!(heap.brk(&mut mem, BASE + PAGE, 1), BASE + PAGE);
        assert_eq!(heap.brk(&mut mem, a + PAGE, 1), BASE + PAGE);
    }

    #[test]
    fn madvise_zeroes_in_place_and_keeps_the_mapping() {
        let (mut heap, mut mem) = arena(0, 0);
        let a = heap.mmap(&mut mem, 0, 2 * PAGE, 3, anon()).unwrap();
        mem.bytes_mut(a, 2 * PAGE as usize).unwrap().fill(9);
        assert_eq!(heap.madvise(&mut mem, a, 2 * PAGE, advice::DONTNEED), 0);
        assert!(
            mem.bytes(a, 2 * PAGE as usize)
                .unwrap()
                .iter()
                .all(|b| *b == 0)
        );
        // Still in use: the next mapping does not take these pages.
        assert_eq!(heap.mmap(&mut mem, 0, PAGE, 3, anon()), Ok(a - PAGE));
        assert_eq!(heap.madvise(&mut mem, a, PAGE, 99), -errno::EINVAL);
        assert_eq!(heap.madvise(&mut mem, a, PAGE, advice::NORMAL), 0);
    }

    /// A length near the top of the address space overflowed when rounded to pages, which panicked
    /// the sentry (found by the property test of memory calls). It is an errno now.
    #[test]
    fn a_huge_length_is_an_errno_and_not_a_panic() {
        let (mut heap, mut mem) = arena(0, 0);
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mprotect(a, u64::MAX, 3), -errno::ENOMEM);
        assert_eq!(heap.munmap(a, u64::MAX, 1), -errno::EINVAL);
        assert_eq!(
            heap.madvise(&mut mem, a, u64::MAX, advice::DONTNEED),
            -errno::ENOMEM
        );
        assert_eq!(
            heap.mmap(&mut mem, 0, u64::MAX, 3, anon()),
            Err(errno::ENOMEM)
        );
    }

    #[test]
    fn mprotect_accepts_every_protection_linux_has_and_checks_the_range() {
        let (mut heap, mut mem) = arena(0, 0);
        let a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(heap.mprotect(a, PAGE, prot::READ | prot::WRITE), 0);
        assert_eq!(
            heap.mprotect(a, PAGE, prot::READ),
            0,
            "accepted, not enforced (ADR 0027)"
        );
        assert_eq!(heap.mprotect(a + 1, PAGE, 3), -errno::EINVAL);
        assert_eq!(heap.mprotect(BASE + SIZE, PAGE, 3), -errno::ENOMEM);
    }

    #[test]
    fn a_block_free_for_the_hold_time_is_given_back_only_above_the_reserve() {
        let hold = 100;
        let (mut heap, mut mem) = arena(0, hold);
        // Use one block, then free it: it is free from tick 10.
        let a = heap.mmap(&mut mem, 0, BLOCK, 3, anon()).unwrap();
        assert_eq!(heap.munmap(a, BLOCK, 10), 0);
        // Not yet: the hold has not passed.
        assert_eq!(heap.release_due(50), None);
        // Given back once the hold has passed, with the whole block.
        assert_eq!(
            heap.release_due(10 + hold),
            Some(Release {
                addr: TOP,
                len: BLOCK
            })
        );
        // Released once: nothing more is due for it.
        assert_eq!(heap.release_due(10 + hold + 1), None);
    }

    #[test]
    fn a_reserve_keeps_free_memory_warm() {
        let hold = 100;
        // A reserve bigger than the free memory keeps everything warm.
        let (mut heap, mut mem) = arena(SIZE, hold);
        let a = heap.mmap(&mut mem, 0, BLOCK, 3, anon()).unwrap();
        heap.munmap(a, BLOCK, 10);
        assert_eq!(heap.release_due(10 + hold), None);
    }

    #[test]
    fn a_reused_block_is_not_due_until_it_is_free_again() {
        let hold = 100;
        let (mut heap, mut mem) = arena(0, hold);
        let a = heap.mmap(&mut mem, 0, BLOCK, 3, anon()).unwrap();
        heap.munmap(a, BLOCK, 10);
        // The page is taken from the top block, which is in use again.
        let b = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(b, TOP + BLOCK - PAGE);
        assert_eq!(heap.release_due(10 + hold), None);
        heap.munmap(b, PAGE, 30);
        // Free again from tick 30: due at 30 plus the hold, with no reserve.
        assert_eq!(
            heap.release_due(30 + hold),
            Some(Release {
                addr: TOP,
                len: BLOCK
            })
        );
    }

    #[test]
    fn a_block_with_a_page_in_use_is_never_due() {
        let (mut heap, mut mem) = arena(0, 0);
        let _a = heap.mmap(&mut mem, 0, PAGE, 3, anon()).unwrap();
        assert_eq!(heap.release_due(1 << 40), None);
    }
}
