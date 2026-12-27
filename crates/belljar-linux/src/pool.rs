//! The world's memory as 2 MiB blocks: a pool the sentry hands out to the program's
//! address space when a block is first touched, takes back when nothing maps it, and gives back
//! to the host when it has stayed free past the hold time above the warm reserve (moved
//! here from the arena).
//!
//! A block is *dirty* once the world has used it. The caller records each block `take` hands out
//! where the host reads it after the world, and the host zeroes those blocks only, so a world
//! costs the blocks it touched and not the pool's size. A block handed out again in the same
//! world is zeroed first; a block that was never dirty is already zero, so handing it out costs
//! nothing.
//!
//! A pool is about 140 KiB, so it is made in place (`EMPTY`, then `reset`), never moved.

/// The size of a block: 2 MiB, the unit of the program's page tables and of the give-back.
pub const BLOCK: u64 = 2 << 20;
/// The most blocks a pool holds: 32 GiB.
pub const MAX_BLOCKS: usize = 16384;

/// Why a block was first taken. The order matches the peak counters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Origin {
    /// Blocks supplied at reset, including the initial stack.
    Initial,
    /// A fault in a loaded segment.
    Segment,
    /// A fault in the program break.
    Break,
    /// A fault in the main stack.
    Stack,
    /// A mapping span smaller than a block.
    SmallMapping,
    /// A mapping span at least one block long.
    LargeMapping,
    /// The backing block of a slot containing a level three table.
    Slot,
    /// A level three page table.
    L3,
    /// A private copy after a fork.
    Copy,
    /// Backing acquired while servicing a call.
    Call,
}

/// Number of disjoint allocation origins.
pub const ORIGINS: usize = Origin::Call as usize + 1;

#[cfg(feature = "counts")]
struct Usage {
    origin: [Origin; MAX_BLOCKS],
    current: [u32; ORIGINS],
    peak: [u32; ORIGINS],
    live: u32,
    high: u32,
    context: Origin,
}

#[cfg(feature = "counts")]
impl Usage {
    const EMPTY: Self = Self {
        origin: [Origin::Initial; MAX_BLOCKS],
        current: [0; ORIGINS],
        peak: [0; ORIGINS],
        live: 0,
        high: 0,
        context: Origin::Call,
    };

    fn add(&mut self, block: usize, origin: Origin) {
        self.origin[block] = origin;
        self.current[origin as usize] += 1;
        self.live += 1;
        if self.live > self.high {
            self.high = self.live;
            self.peak = self.current;
        }
    }

    fn remove(&mut self, block: usize) {
        self.current[self.origin[block] as usize] -= 1;
        self.live -= 1;
    }
}
/// The words of a bitmap of `MAX_BLOCKS` bits.
pub const WORDS: usize = MAX_BLOCKS / 64;

/// A block the caller gives back to the host: its index in the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    /// The block's index in the pool.
    pub block: u32,
}

/// A block handed out: its index, and whether it holds bytes of earlier use and must be zeroed
/// before the program sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Taken {
    /// The block's index in the pool.
    pub block: u32,
    /// Whether the block was used before in this world.
    pub zero: bool,
}

/// The pool: which blocks are in use, which the world has dirtied, and since when each free one
/// has been free.
pub struct Pool {
    blocks: usize,
    used: [u64; WORDS],
    dirty: [u64; WORDS],
    released: [u64; WORDS],
    /// The blocks freed in this world: `free_since` holds when, for these only.
    freed: [u64; WORDS],
    /// When each freed block last became free, in counter ticks. Read only where `freed` is set,
    /// so `reset` does not clear its 128 KiB.
    free_since: [u64; MAX_BLOCKS],
    /// For each block, how many more address spaces than one map it after a `fork`:
    /// zero for a block one space holds. Only the blocks in use are read, and `reset` clears the
    /// pool's.
    shares: [u8; MAX_BLOCKS],
    /// Free memory kept warm, in blocks: above it, free blocks go back to the host.
    reserve: u64,
    /// How long a block stays free before it may go back, in counter ticks.
    hold: u64,
    /// Whether some freed block may be due.
    waiting: bool,
    /// The lowest index that may be free: every block below it is in use.
    low: usize,
    /// The blocks that hold the host's memory now: dirty and not given back, in use or warm.
    held: usize,
    /// The most blocks held at once in this world.
    peak: usize,
    #[cfg(feature = "counts")]
    usage: Usage,
}

fn get(map: &[u64], i: usize) -> bool {
    map[i / 64] & (1 << (i % 64)) != 0
}

fn put(map: &mut [u64], i: usize, value: bool) {
    if value {
        map[i / 64] |= 1 << (i % 64);
    } else {
        map[i / 64] &= !(1 << (i % 64));
    }
}

impl Pool {
    /// Only after the host has replaced this released range with fresh zero pages.
    pub fn replaced(&mut self, block: u32) {
        let i = block as usize;
        if i < self.blocks && get(&self.released, i) && !get(&self.used, i) {
            put(&mut self.dirty, i, false);
        }
    }

    /// A pool of no blocks: every `take` is `None` until `reset`.
    pub const EMPTY: Pool = Pool {
        blocks: 0,
        used: [0; WORDS],
        dirty: [0; WORDS],
        released: [0; WORDS],
        freed: [0; WORDS],
        free_since: [0; MAX_BLOCKS],
        shares: [0; MAX_BLOCKS],
        reserve: 0,
        hold: 0,
        waiting: false,
        low: 0,
        held: 0,
        peak: 0,
        #[cfg(feature = "counts")]
        usage: Usage::EMPTY,
    };

    /// Makes this a pool of `blocks` blocks, whose first `loaded` blocks the host has filled with
    /// the program and its stack, so they are in use and dirty. `reserve` is in bytes; `hold` in
    /// ticks. `None`, and the pool unchanged, when the counts do not fit.
    pub fn reset(&mut self, blocks: usize, loaded: usize, reserve: u64, hold: u64) -> Option<()> {
        if blocks > MAX_BLOCKS || loaded > blocks {
            return None;
        }
        self.blocks = blocks;
        let words = blocks.div_ceil(64);
        for map in [
            &mut self.used,
            &mut self.dirty,
            &mut self.released,
            &mut self.freed,
        ] {
            map[..words].fill(0);
        }
        self.shares[..blocks].fill(0);
        self.reserve = reserve / BLOCK;
        self.hold = hold;
        self.waiting = false;
        self.low = loaded;
        self.held = loaded;
        self.peak = loaded;
        #[cfg(feature = "counts")]
        {
            // Only live entries are read. Avoid a MAX_BLOCKS temporary on the guest stack.
            self.usage.current.fill(0);
            self.usage.peak.fill(0);
            self.usage.live = 0;
            self.usage.high = 0;
            self.usage.context = Origin::Call;
        }
        for i in 0..loaded {
            #[cfg(feature = "counts")]
            self.usage.add(i, Origin::Initial);
            put(&mut self.used, i, true);
            put(&mut self.dirty, i, true);
        }
        Some(())
    }

    /// The number of blocks.
    pub fn blocks(&self) -> usize {
        self.blocks
    }

    /// The number of blocks in use.
    pub fn count_used(&self) -> usize {
        self.used.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// The most blocks that held the host's memory at once in this world: in use, or free and
    /// kept warm, from the blocks the host loaded on. A world's peak memory, in blocks, which the
    /// whole blocks bound: a block's pages the world never touched may hold no memory.
    pub fn peak_held(&self) -> usize {
        self.peak
    }

    /// Hands out the lowest free block, or `None` when every block is in use.
    pub fn take(&mut self) -> Option<Taken> {
        #[cfg(feature = "counts")]
        let origin = self.usage.context;
        #[cfg(not(feature = "counts"))]
        let origin = Origin::Call;
        self.take_for(origin)
    }

    /// Default origin while the sentry holds the translation fault lock.
    #[cfg(feature = "counts")]
    pub fn set_context(&mut self, origin: Origin) {
        self.usage.context = origin;
    }

    /// Live blocks by origin at the first maximum. Excludes free warm blocks.
    #[cfg(feature = "counts")]
    pub fn peak_origins(&self) -> &[u32; ORIGINS] {
        &self.usage.peak
    }

    /// Like `take`, with a specific allocation origin for counts builds.
    #[inline]
    pub fn take_for(&mut self, _origin: Origin) -> Option<Taken> {
        let mut i = self.low;
        while i < self.blocks {
            let word = self.used[i / 64] | ((1u64 << (i % 64)) - 1);
            if word == u64::MAX {
                i = (i / 64 + 1) * 64;
                continue;
            }
            i = (i / 64) * 64 + (!word).trailing_zeros() as usize;
            if i >= self.blocks {
                break;
            }
            let zero = get(&self.dirty, i);
            // A block clean or given back takes the host's memory again once it is touched.
            if !zero || get(&self.released, i) {
                self.held += 1;
                self.peak = self.peak.max(self.held);
            }
            put(&mut self.used, i, true);
            put(&mut self.dirty, i, true);
            put(&mut self.released, i, false);
            put(&mut self.freed, i, false);
            self.shares[i] = 0;
            self.low = i + 1;
            #[cfg(feature = "counts")]
            self.usage.add(i, _origin);
            return Some(Taken {
                block: i as u32,
                zero,
            });
        }
        self.low = self.blocks;
        None
    }

    /// Records that one more address space maps `block`, which is in use. Every
    /// holder gives the block back with [`Pool::free`], and the block is free when the last has.
    /// `false`, and nothing recorded, for a block not in use or one that 255 spaces already share.
    pub fn share(&mut self, block: u32) -> bool {
        let i = block as usize;
        if i >= self.blocks || !get(&self.used, i) || self.shares[i] == u8::MAX {
            return false;
        }
        self.shares[i] += 1;
        true
    }

    /// Whether more than one address space maps `block`.
    pub fn is_shared(&self, block: u32) -> bool {
        (block as usize) < self.blocks && self.shares[block as usize] != 0
    }

    /// Takes a block back at counter `now`: one holder lets go of it, and it is free when none is
    /// left. A block not in use is ignored.
    pub fn free(&mut self, block: u32, now: u64) {
        let i = block as usize;
        if i >= self.blocks || !get(&self.used, i) {
            return;
        }
        if self.shares[i] != 0 {
            self.shares[i] -= 1;
            return;
        }
        put(&mut self.used, i, false);
        #[cfg(feature = "counts")]
        self.usage.remove(i);
        put(&mut self.freed, i, true);
        self.free_since[i] = now;
        self.waiting = true;
        self.low = self.low.min(i);
    }

    /// When `block` last became free, in counter ticks, or what that word held before this world
    /// freed it. A caller compares two readings: a block in use that is freed between
    /// them reads differently after.
    pub fn freed_at(&self, block: u32) -> u64 {
        self.free_since.get(block as usize).copied().unwrap_or(0)
    }

    /// Whether `block` is in use.
    pub fn in_use(&self, block: u32) -> bool {
        (block as usize) < self.blocks && get(&self.used, block as usize)
    }

    /// Free blocks that still hold the host's memory: dirty, free and not given back.
    fn warm(&self) -> u64 {
        let mut n = 0u64;
        for w in 0..self.blocks.div_ceil(64) {
            n += u64::from((self.dirty[w] & !self.used[w] & !self.released[w]).count_ones());
        }
        n
    }

    /// The next free block to give back to the host, if one has been free for the hold time and
    /// the warm free memory is above the reserve. The caller asks the host for each in turn.
    pub fn release_due(&mut self, now: u64) -> Option<Release> {
        if !self.waiting {
            return None;
        }
        let mut waiting = false;
        for w in 0..self.blocks.div_ceil(64) {
            let mut bits = self.freed[w] & !self.used[w] & !self.released[w];
            while bits != 0 {
                let i = w * 64 + bits.trailing_zeros() as usize;
                bits &= bits - 1;
                waiting = true;
                if now.saturating_sub(self.free_since[i]) < self.hold {
                    continue;
                }
                if self.warm() <= self.reserve {
                    return None;
                }
                put(&mut self.released, i, true);
                self.held -= 1;
                return Some(Release { block: i as u32 });
            }
        }
        self.waiting = waiting;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::boxed::Box;

    fn pool(blocks: usize, loaded: usize, reserve: u64, hold: u64) -> Box<Pool> {
        let mut p = Box::new(Pool::EMPTY);
        p.reset(blocks, loaded, reserve, hold).unwrap();
        p
    }

    #[test]
    #[cfg(feature = "counts")]
    fn peak_origins_follow_last_release_reuse_and_reset() {
        let mut p = pool(4, 1, 0, 0);
        p.set_context(Origin::Stack);
        let a = p.take().unwrap();
        assert!(p.share(a.block));
        p.free(a.block, 1);
        p.take_for(Origin::Copy).unwrap();
        assert_eq!(p.peak_origins()[Origin::Stack as usize], 1);
        p.free(a.block, 2);
        assert_eq!(p.take_for(Origin::L3).unwrap().block, a.block);
        assert_eq!(p.peak_origins()[Origin::Stack as usize], 1);
        p.take_for(Origin::Slot).unwrap();
        assert_eq!(p.peak_origins()[Origin::Stack as usize], 0);
        assert_eq!(p.peak_origins().iter().sum::<u32>(), 4);
        p.reset(4, 0, 0, 0).unwrap();
        assert_eq!(p.peak_origins(), &[0; ORIGINS]);
        p.take().unwrap();
        assert_eq!(p.peak_origins()[Origin::Call as usize], 1);
    }

    #[test]
    fn the_loaded_blocks_are_in_use_and_the_rest_is_clean() {
        let mut pool = pool(100, 3, 0, 0);
        assert!(pool.in_use(2) && !pool.in_use(3));
        assert_eq!(
            pool.count_used(),
            3,
            "sysinfo counts the loaded blocks as used"
        );
        assert_eq!(
            pool.take(),
            Some(Taken {
                block: 3,
                zero: false
            }),
            "a block never used is already zero"
        );
    }

    #[test]
    fn a_block_used_before_is_zeroed_when_handed_out_again() {
        let mut pool = pool(4, 0, 0, 0);
        let a = pool.take().unwrap();
        pool.free(a.block, 10);
        assert_eq!(
            pool.take(),
            Some(Taken {
                block: a.block,
                zero: true
            })
        );
    }

    #[test]
    fn freed_at_moves_when_the_last_holder_lets_go_and_not_before() {
        let mut pool = pool(4, 0, 0, 0);
        let a = pool.take().unwrap().block;
        assert!(pool.share(a));
        let before = pool.freed_at(a);
        pool.free(a, 50);
        assert_eq!(
            pool.freed_at(a),
            before,
            "a space let go, another still holds it"
        );
        pool.free(a, 60);
        assert_eq!(pool.freed_at(a), 60, "the last holder let go");
        assert_eq!(pool.freed_at(MAX_BLOCKS as u32), 0, "a block past the pool");
    }

    #[test]
    fn an_exhausted_pool_gives_none_and_a_bad_count_is_refused() {
        let mut p = pool(2, 0, 0, 0);
        assert!(p.take().is_some() && p.take().is_some());
        assert_eq!(p.take(), None);
        assert!(p.reset(MAX_BLOCKS + 1, 0, 0, 0).is_none());
        assert!(p.reset(4, 5, 0, 0).is_none());
        assert_eq!(Pool::EMPTY.blocks(), 0);
    }

    #[test]
    fn a_reset_forgets_the_last_world() {
        let mut p = pool(4, 0, 0, 0);
        p.take().unwrap();
        p.reset(4, 0, 0, 0).unwrap();
        assert_eq!(
            p.take(),
            Some(Taken {
                block: 0,
                zero: false
            })
        );
    }

    #[test]
    fn take_skips_whole_words_in_use() {
        let mut pool = pool(150, 130, 0, 0);
        assert_eq!(pool.take().unwrap().block, 130);
        pool.free(5, 1);
        assert_eq!(pool.take().unwrap().block, 5, "the lowest free block first");
    }

    #[test]
    fn only_a_replaced_released_block_can_skip_the_next_clear() {
        let mut p = pool(1, 0, 0, 0);
        let block = p.take().unwrap().block;
        p.replaced(block);
        p.free(block, 1);
        p.replaced(block);
        assert!(p.take().unwrap().zero);
        p.free(block, 2);
        assert_eq!(p.release_due(2), Some(Release { block }));
        assert!(p.take().unwrap().zero);
        p.free(block, 3);
        assert_eq!(p.release_due(3), Some(Release { block }));
        p.replaced(block);
        assert!(!p.take().unwrap().zero);
        p.free(block, 4);
        assert!(p.take().unwrap().zero);
        assert_eq!(p.peak_held(), 1);
    }

    #[test]
    fn a_free_block_goes_back_after_the_hold_and_only_above_the_reserve() {
        let mut pool = pool(8, 0, BLOCK, 100);
        let a = pool.take().unwrap().block;
        let b = pool.take().unwrap().block;
        pool.free(a, 10);
        assert_eq!(pool.release_due(50), None, "inside the hold");
        assert_eq!(pool.release_due(200), None, "one warm block is the reserve");
        pool.free(b, 20);
        assert_eq!(pool.release_due(200), Some(Release { block: a }));
        assert_eq!(pool.release_due(200), None, "back at the reserve");
        let again = pool.take().unwrap();
        assert_eq!(again.block, a);
        assert!(again.zero, "a block given back may hold old bytes");
    }

    #[test]
    fn a_shared_block_is_free_when_its_last_holder_lets_go() {
        let mut pool = pool(8, 0, 0, 0);
        let a = pool.take().unwrap().block;
        assert!(!pool.is_shared(a));
        assert!(pool.share(a) && pool.share(a), "two more holders");
        assert!(pool.is_shared(a));
        pool.free(a, 5);
        pool.free(a, 6);
        assert!(pool.in_use(a), "one holder is left");
        assert!(!pool.is_shared(a), "and it holds the block alone");
        pool.free(a, 7);
        assert!(!pool.in_use(a));
        assert_eq!(pool.take().map(|t| t.block), Some(a));
        assert!(
            !pool.is_shared(a),
            "a block handed out again is held by one"
        );
    }

    #[test]
    fn only_a_block_in_use_is_shared_and_a_reset_forgets_the_shares() {
        let mut pool = pool(4, 0, 0, 0);
        assert!(!pool.share(1), "not in use");
        assert!(!pool.share(99), "not a block");
        let a = pool.take().unwrap().block;
        assert!(pool.share(a));
        pool.reset(4, 0, 0, 0).unwrap();
        assert!(!pool.is_shared(a));
        let b = pool.take().unwrap().block;
        for _ in 0..255 {
            assert!(pool.share(b));
        }
        assert!(!pool.share(b), "the count is a byte");
    }

    #[test]
    fn a_block_not_in_use_is_never_given_back() {
        let mut pool = pool(8, 0, 0, 0);
        pool.free(5, 1);
        assert_eq!(
            pool.release_due(10),
            None,
            "freeing a block not in use is ignored"
        );
    }

    #[test]
    fn the_peak_counts_the_blocks_held_at_once_and_a_block_given_back_leaves_it() {
        let mut p = pool(16, 2, 0, 10);
        assert_eq!(p.peak_held(), 2, "the loaded blocks");
        let a = p.take().unwrap();
        let b = p.take().unwrap();
        assert_eq!(p.peak_held(), 4);
        // A block freed and taken again was held all along.
        p.free(b.block, 0);
        let again = p.take().unwrap();
        assert_eq!(again.block, b.block);
        assert_eq!(p.peak_held(), 4);
        // Freed blocks given back hold nothing: taking one again is held once more, under the
        // peak.
        p.free(a.block, 0);
        p.free(again.block, 0);
        while p.release_due(100).is_some() {}
        p.take().unwrap();
        p.take().unwrap();
        assert_eq!(p.peak_held(), 4);
        p.take().unwrap();
        assert_eq!(p.peak_held(), 5);
        p.reset(16, 1, 0, 10).unwrap();
        assert_eq!(p.peak_held(), 1, "a reset starts again");
    }
}
