//! The world's memory as 2 MiB blocks (ADR 0029): a pool the sentry hands out to the program's
//! address space when a block is first touched, takes back when nothing maps it, and gives back
//! to the host when it has stayed free past the hold time above the warm reserve (ADR 0010,
//! decision 4, moved here from the arena).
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
    /// Free memory kept warm, in blocks: above it, free blocks go back to the host.
    reserve: u64,
    /// How long a block stays free before it may go back, in counter ticks.
    hold: u64,
    /// Whether some freed block may be due.
    waiting: bool,
    /// The lowest index that may be free: every block below it is in use.
    low: usize,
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
    /// A pool of no blocks: every `take` is `None` until `reset`.
    pub const EMPTY: Pool = Pool {
        blocks: 0,
        used: [0; WORDS],
        dirty: [0; WORDS],
        released: [0; WORDS],
        freed: [0; WORDS],
        free_since: [0; MAX_BLOCKS],
        reserve: 0,
        hold: 0,
        waiting: false,
        low: 0,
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
        self.reserve = reserve / BLOCK;
        self.hold = hold;
        self.waiting = false;
        self.low = loaded;
        for i in 0..loaded {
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

    /// Hands out the lowest free block, or `None` when every block is in use.
    pub fn take(&mut self) -> Option<Taken> {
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
            put(&mut self.used, i, true);
            put(&mut self.dirty, i, true);
            put(&mut self.released, i, false);
            put(&mut self.freed, i, false);
            self.low = i + 1;
            return Some(Taken {
                block: i as u32,
                zero,
            });
        }
        self.low = self.blocks;
        None
    }

    /// Takes a block back at counter `now`. A block not in use is ignored.
    pub fn free(&mut self, block: u32, now: u64) {
        let i = block as usize;
        if i >= self.blocks || !get(&self.used, i) {
            return;
        }
        put(&mut self.used, i, false);
        put(&mut self.freed, i, true);
        self.free_since[i] = now;
        self.waiting = true;
        self.low = self.low.min(i);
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
    fn a_block_not_in_use_is_never_given_back() {
        let mut pool = pool(8, 0, 0, 0);
        pool.free(5, 1);
        assert_eq!(
            pool.release_due(10),
            None,
            "freeing a block not in use is ignored"
        );
    }
}
