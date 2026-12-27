//! What a run cost inside the sentry: counts of the events the sentry's lock, faults, zeroing,
//! file mappings and copies handle, and the ticks they took. A counts build (the `counts`
//! feature) keeps them and the host reads them after the run (`Outcome::counts`); a normal build
//! has every function here empty, so it pays nothing. The table is the one list of names: the host
//! and the schema read it, and each event names its index here, never a number of its own.

/// One count: its name, as ledgerbook and the `--json` output show it, and its unit.
pub struct Counter {
    /// The name.
    pub name: &'static str,
    /// The unit: `count`, `ticks`, `bytes` or `blocks`.
    pub unit: &'static str,
}

/// The sentry's lock: how many times it was taken, and the ticks waited for it and held.
pub const LOCKS: usize = 0;
/// Ticks waited for the lock.
pub const LOCK_WAIT_TICKS: usize = 1;
/// Ticks the lock was held.
pub const LOCK_HOLD_TICKS: usize = 2;
/// Faults the sentry handled.
pub const FAULTS: usize = 3;
/// Ticks the faults took.
pub const FAULT_TICKS: usize = 4;
/// The most pool blocks in use at once.
pub const POOL_PEAK_BLOCKS: usize = 5;
/// Pool blocks zeroed before they were handed out.
pub const BLOCKS_ZEROED: usize = 6;
/// Ticks the zeroing took.
pub const ZERO_TICKS: usize = 7;
/// Pool blocks backed for a program by a fault on a page it has not had. A block the loader or the
/// sentry takes directly is not counted here.
pub const BLOCKS_BACKED: usize = 8;
/// Image files copied into the pool.
pub const IMAGE_COPIES: usize = 9;
/// Bytes of those copies.
pub const IMAGE_COPY_BYTES: usize = 10;
/// Layer files copied into the pool.
pub const LAYER_COPIES: usize = 11;
/// Bytes of those copies.
pub const LAYER_COPY_BYTES: usize = 12;
/// File mappings made.
pub const IMAGE_MAPPINGS: usize = 13;
/// Image copies made for a fixed mapping at another address.
pub const IMAGE_COPIES_FIXED: usize = 14;
/// Image copies made for a mapping the sentry placed.
pub const IMAGE_COPIES_PLACED: usize = 15;
/// Pages of image files named in level 3 tables instead of copied.
pub const IMAGE_NAMED: usize = 16;
/// Bytes named that way.
pub const IMAGE_NAMED_BYTES: usize = 17;
/// Ticks naming took.
pub const IMAGE_NAMED_TICKS: usize = 18;
/// Pages of a table slot copied at their first write.
pub const PAGE_COPIES: usize = 19;
/// Slots that took a block for their pages that are not a file's.
pub const SLOT_FILLS: usize = 20;
/// Level 3 table blocks taken from the pool.
pub const TABLE_BLOCKS: usize = 21;
/// Slot blocks copied at a write after a fork.
pub const SLOT_BLOCK_COPIES: usize = 22;
/// Table slots given back.
pub const SLOT_UNBACKS: usize = 23;
/// Translations removed page by page.
pub const PAGE_FORGETS: usize = 24;
/// Ticks removing translations took.
pub const PAGE_FORGET_TICKS: usize = 25;
/// Ticks zeroing pages of a table slot took.
pub const ZERO_PAGES_TICKS: usize = 26;
/// Ticks the page copies took.
pub const PAGE_COPY_TICKS: usize = 27;
/// Ticks mapping an image took.
pub const MAP_IMAGE_TICKS: usize = 28;
/// Calls answered in another address space than the call before, whose record of the memory the
/// sentry moved in.
pub const SPACE_SWITCHES: usize = 29;
/// Ticks those moves took.
pub const SPACE_SWITCH_TICKS: usize = 30;
/// Times the lock was taken only to ask whether a signal is due.
pub const SIGNAL_CHECKS: usize = 31;
/// Ticks spent zeroing the backed parts of a range that a mapping, the break or `madvise` makes
/// read as zero, as a call asks (not a block zeroed when it is backed).
pub const RANGE_ZERO_TICKS: usize = 32;
/// Bytes zeroed that way.
pub const RANGE_ZERO_BYTES: usize = 33;
/// Bytes of those zeroed after the sentry's lock was let go.
pub const ZERO_OUTSIDE_BYTES: usize = 34;
/// Blocks a `fork` shared, copied at a write so the writer has a block of its own.
pub const BLOCK_COPIES: usize = 35;
/// Ticks those copies took.
pub const BLOCK_COPY_TICKS: usize = 36;
/// Of those copies, the ones made after the sentry's lock was let go.
pub const BLOCK_COPIES_OUTSIDE: usize = 37;
/// Copies made after the lock and then dropped, because the entry no longer named the block when
/// the lock was taken again.
pub const BLOCK_COPIES_DROPPED: usize = 38;

/// Start of the live block breakdown in pool origin order.
pub const PEAK_ORIGINS: usize = 39;
/// Copy the bytes before publishing a writable file page.
pub const PAGE_DATA_TICKS: usize = PEAK_ORIGINS + crate::pool::ORIGINS;
/// Synchronize the copied instructions and data.
pub const PAGE_SYNC_TICKS: usize = PAGE_DATA_TICKS + 1;
/// Replace the translation and invalidate its old entry.
pub const PAGE_REMAP_TICKS: usize = PAGE_SYNC_TICKS + 1;

/// First locked block copy count by system call family.
pub const LOCKED_COPY: usize = PAGE_REMAP_TICKS + 1;

/// Every count, in index order.
pub const COUNTERS: [Counter; CLOCK_WAIT_TICKS + 1] = [
    Counter {
        name: "locks",
        unit: "count",
    },
    Counter {
        name: "lock_wait_ticks",
        unit: "ticks",
    },
    Counter {
        name: "lock_hold_ticks",
        unit: "ticks",
    },
    Counter {
        name: "faults",
        unit: "count",
    },
    Counter {
        name: "fault_ticks",
        unit: "ticks",
    },
    Counter {
        name: "pool_peak_blocks",
        unit: "blocks",
    },
    Counter {
        name: "blocks_zeroed",
        unit: "count",
    },
    Counter {
        name: "zero_ticks",
        unit: "ticks",
    },
    Counter {
        name: "blocks_backed",
        unit: "count",
    },
    Counter {
        name: "image_copies",
        unit: "count",
    },
    Counter {
        name: "image_copy_bytes",
        unit: "bytes",
    },
    Counter {
        name: "layer_copies",
        unit: "count",
    },
    Counter {
        name: "layer_copy_bytes",
        unit: "bytes",
    },
    Counter {
        name: "image_mappings",
        unit: "count",
    },
    Counter {
        name: "image_copies_fixed",
        unit: "count",
    },
    Counter {
        name: "image_copies_placed",
        unit: "count",
    },
    Counter {
        name: "image_named",
        unit: "count",
    },
    Counter {
        name: "image_named_bytes",
        unit: "bytes",
    },
    Counter {
        name: "image_named_ticks",
        unit: "ticks",
    },
    Counter {
        name: "page_copies",
        unit: "count",
    },
    Counter {
        name: "slot_fills",
        unit: "count",
    },
    Counter {
        name: "table_blocks",
        unit: "count",
    },
    Counter {
        name: "slot_block_copies",
        unit: "count",
    },
    Counter {
        name: "slot_unbacks",
        unit: "count",
    },
    Counter {
        name: "page_forgets",
        unit: "count",
    },
    Counter {
        name: "page_forget_ticks",
        unit: "ticks",
    },
    Counter {
        name: "zero_pages_ticks",
        unit: "ticks",
    },
    Counter {
        name: "page_copy_ticks",
        unit: "ticks",
    },
    Counter {
        name: "map_image_ticks",
        unit: "ticks",
    },
    Counter {
        name: "space_switches",
        unit: "count",
    },
    Counter {
        name: "space_switch_ticks",
        unit: "ticks",
    },
    Counter {
        name: "signal_checks",
        unit: "count",
    },
    Counter {
        name: "range_zero_ticks",
        unit: "ticks",
    },
    Counter {
        name: "range_zero_bytes",
        unit: "bytes",
    },
    Counter {
        name: "zero_outside_bytes",
        unit: "bytes",
    },
    Counter {
        name: "block_copies",
        unit: "count",
    },
    Counter {
        name: "block_copy_ticks",
        unit: "ticks",
    },
    Counter {
        name: "block_copies_outside",
        unit: "count",
    },
    Counter {
        name: "block_copies_dropped",
        unit: "count",
    },
    Counter {
        name: "peak_initial_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_segment_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_break_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_stack_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_small_mapping_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_large_mapping_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_slot_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_l3_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_copy_blocks",
        unit: "blocks",
    },
    Counter {
        name: "peak_call_blocks",
        unit: "blocks",
    },
    Counter {
        name: "page_data_ticks",
        unit: "ticks",
    },
    Counter {
        name: "page_sync_ticks",
        unit: "ticks",
    },
    Counter {
        name: "page_remap_ticks",
        unit: "ticks",
    },
    Counter {
        name: "locked_copy_read",
        unit: "count",
    },
    Counter {
        name: "locked_copy_stat",
        unit: "count",
    },
    Counter {
        name: "locked_copy_clock",
        unit: "count",
    },
    Counter {
        name: "locked_copy_random",
        unit: "count",
    },
    Counter {
        name: "locked_copy_clone",
        unit: "count",
    },
    Counter {
        name: "locked_copy_exec",
        unit: "count",
    },
    Counter {
        name: "locked_copy_map",
        unit: "count",
    },
    Counter {
        name: "locked_copy_wait",
        unit: "count",
    },
    Counter {
        name: "locked_copy_other",
        unit: "count",
    },
    Counter {
        name: "svc_entries",
        unit: "count",
    },
    Counter {
        name: "svc_clock_gettime",
        unit: "count",
    },
    Counter {
        name: "svc_gettimeofday",
        unit: "count",
    },
    Counter {
        name: "svc_gettid",
        unit: "count",
    },
    Counter {
        name: "svc_getpid",
        unit: "count",
    },
    Counter {
        name: "svc_getppid",
        unit: "count",
    },
    Counter {
        name: "clock_locks",
        unit: "count",
    },
    Counter {
        name: "clock_wait_ticks",
        unit: "ticks",
    },
];

/// System call entries followed by the five clock and identity calls.
pub const SVC: usize = LOCKED_COPY + 9;
/// Dispatch locks taken for clock_gettime and gettimeofday.
pub const CLOCK_LOCKS: usize = SVC + 6;
/// Wait ticks of those acquisitions, included in LOCK_WAIT_TICKS.
pub const CLOCK_WAIT_TICKS: usize = CLOCK_LOCKS + 1;

/// Whether this build keeps the counts.
pub const ENABLED: bool = cfg!(feature = "counts");
/// The result block's word that is 1 when the counts follow it, and 0 otherwise (the host's
/// `RESULT` in belljar-hvf).
pub const FLAG_WORD: usize = 7;
/// The result block's word the first count is written to; the count `i` is at `FIRST_WORD + i`.
pub const FIRST_WORD: usize = 8;
/// The result block's word the world's peak memory is written to, in pool blocks
/// ([`crate::Pool::peak_held`]): the block's last word, after every count.
pub const PEAK_WORD: usize = 95;

#[cfg(feature = "counts")]
mod keep {
    use super::COUNTERS;
    use core::sync::atomic::{AtomicU64, Ordering};

    static COUNTS: [AtomicU64; COUNTERS.len()] = [const { AtomicU64::new(0) }; COUNTERS.len()];

    /// Adds `v` to the count `i`.
    pub fn add(i: usize, v: u64) {
        COUNTS[i].fetch_add(v, Ordering::Relaxed);
    }

    /// Keeps the largest `v` seen in the count `i`.
    pub fn max(i: usize, v: u64) {
        COUNTS[i].fetch_max(v, Ordering::Relaxed);
    }

    /// The count `i`.
    pub fn read(i: usize) -> u64 {
        COUNTS[i].load(Ordering::Relaxed)
    }

    /// The guest's generic counter, in ticks.
    #[inline(always)]
    pub fn now() -> u64 {
        let v: u64;
        // SAFETY: reading the virtual counter has no effect.
        unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg) v, options(nomem, nostack)) };
        v
    }
}

#[cfg(not(feature = "counts"))]
mod keep {
    /// Does nothing: the build keeps no counts.
    #[inline(always)]
    pub fn add(_i: usize, _v: u64) {}
    /// Does nothing: the build keeps no counts.
    #[inline(always)]
    pub fn max(_i: usize, _v: u64) {}
    /// Always 0: the build keeps no counts.
    #[inline(always)]
    pub fn read(_i: usize) -> u64 {
        0
    }
    /// Always 0: the build keeps no counts, so no tick is read.
    #[inline(always)]
    pub fn now() -> u64 {
        0
    }
}

pub use keep::{add, max, now, read};

/// Adds the ticks from its creation to its drop to the count `i`, as a guard for a span of code.
pub struct Span {
    index: usize,
    start: u64,
}

/// Starts a span whose ticks go to the count `index` when the guard is dropped.
#[inline(always)]
pub fn span(index: usize) -> Span {
    Span {
        index,
        start: now(),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        add(self.index, now().wrapping_sub(self.start));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_unique_and_fit_the_result_block() {
        let names: std::collections::BTreeSet<_> = COUNTERS.iter().map(|c| c.name).collect();
        assert_eq!(names.len(), COUNTERS.len());
        assert!(
            FIRST_WORD + COUNTERS.len() <= PEAK_WORD && PEAK_WORD < 96,
            "the result block has 96 words, the last the peak's"
        );
        assert!(
            COUNTERS
                .iter()
                .all(|c| matches!(c.unit, "count" | "ticks" | "bytes" | "blocks"))
        );
    }

    #[test]
    fn a_build_without_the_feature_keeps_nothing() {
        if !ENABLED {
            add(LOCKS, 5);
            max(POOL_PEAK_BLOCKS, 9);
            assert_eq!(read(LOCKS), 0);
            assert_eq!(read(POOL_PEAK_BLOCKS), 0);
            assert_eq!(now(), 0);
        }
    }

    #[test]
    fn a_build_with_the_feature_adds_and_keeps_the_largest() {
        if ENABLED {
            let before = read(FAULTS);
            add(FAULTS, 2);
            add(FAULTS, 3);
            assert_eq!(read(FAULTS), before + 5);
            max(POOL_PEAK_BLOCKS, 7);
            max(POOL_PEAK_BLOCKS, 4);
            assert!(read(POOL_PEAK_BLOCKS) >= 7);
        }
    }
}
