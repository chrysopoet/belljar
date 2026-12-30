//! The read set: what a reader read of an image, one bit for each entry number, and the paths it
//! looked for and did not find (ADR k7qa). It lives in memory its caller gives,
//! so a guest keeps it in its own memory, and its threads set it at once.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use crate::image::{Entry, Holder, Image, Number};
use crate::sip;

/// What a reader did to an entry. carboy decides which bits each sets: in format version 2, every
/// access sets the entry's own bit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// A path lookup found the entry.
    Lookup,
    /// The entry was opened.
    Open,
    /// The entry's bytes were read.
    Read,
    /// The entry's metadata was read.
    Stat,
    /// A folder's listing was read.
    List,
}

/// The number of hashes of missing paths a read set holds when its caller has no reason to choose
/// another: 8,192, 64 KiB (ADR k7qa).
pub const DEFAULT_MISSES: usize = 8192;

/// A read set over caller-given memory.
pub struct ReadSet<'m> {
    bits: &'m [AtomicU64],
    misses: &'m [AtomicU64],
    missed: AtomicUsize,
    distinct: bool,
    zero: AtomicBool,
    incomplete: AtomicBool,
}

impl<'m> ReadSet<'m> {
    /// The number of 64-bit words of bits a read set needs for an image with this
    /// [`Image::number_space`].
    pub const fn words_for(number_space: u32) -> usize {
        (number_space as usize).div_ceil(64)
    }

    /// A read set with `bits` (at least [`ReadSet::words_for`] words, all zero) and room for
    /// `misses.len()` missing paths. Bits past the image's numbers are never set.
    pub fn new(bits: &'m [AtomicU64], misses: &'m [AtomicU64]) -> ReadSet<'m> {
        ReadSet {
            bits,
            misses,
            missed: AtomicUsize::new(0),
            distinct: false,
            zero: AtomicBool::new(false),
            incomplete: AtomicBool::new(false),
        }
    }

    /// Like [`Self::new`], but records each missing hash once, in table order.
    /// Provide a fresh, zeroed table with exclusive use by this set. A zero hash
    /// has its own flag since zero means vacant in the table.
    pub fn distinct(bits: &'m [AtomicU64], misses: &'m [AtomicU64]) -> Self {
        Self {
            distinct: true,
            ..Self::new(bits, misses)
        }
    }

    /// Records `access` to the entry `number`. A number the bits cannot hold marks the read set
    /// incomplete: an access is never dropped silently.
    pub fn record(&self, _access: Access, number: Number) {
        match self.bits.get(number as usize / 64) {
            Some(word) => {
                // A bit already set costs a load, not an atomic write: an open, its lookup and its
                // reads all set the entry's one bit (ADR w5ne).
                let bit = 1 << (number % 64);
                if word.load(Ordering::Relaxed) & bit == 0 {
                    word.fetch_or(bit, Ordering::Relaxed);
                }
            }
            None => self.incomplete.store(true, Ordering::Relaxed),
        }
    }

    /// Records a failed lookup. An unrecordable miss marks the set incomplete.
    pub fn record_miss(&self, parts: &[&[u8]]) {
        let at = self.missed.fetch_add(1, Ordering::Relaxed);
        if self.distinct {
            self.insert(miss_hash(parts));
            return;
        }
        match self.misses.get(at) {
            Some(slot) => slot.store(miss_hash(parts), Ordering::Relaxed),
            None => self.incomplete.store(true, Ordering::Relaxed),
        }
    }

    fn insert(&self, hash: u64) {
        if hash == 0 {
            self.zero.store(true, Ordering::Relaxed);
            return;
        }
        let start = (hash as usize).checked_rem(self.misses.len()).unwrap_or(0);
        let (before, after) = self.misses.split_at(start);
        // Slots never change after insertion. A competing writer either
        // recorded this hash or occupied the slot with a different one.
        for slot in after.iter().chain(before) {
            let seen = slot.load(Ordering::Relaxed);
            if seen == hash {
                return;
            }
            if seen == 0 {
                match slot.compare_exchange(0, hash, Ordering::Relaxed, Ordering::Relaxed) {
                    Ok(_) => return,
                    Err(other) if other == hash => return,
                    Err(_) => {}
                }
            }
        }
        self.incomplete.store(true, Ordering::Relaxed);
    }

    /// Whether the entry `number` was read.
    pub fn contains(&self, number: Number) -> bool {
        self.bits
            .get(number as usize / 64)
            .is_some_and(|w| w.load(Ordering::Relaxed) & (1 << (number % 64)) != 0)
    }

    /// Whether an access could not be recorded. A caller that reuses a result on an incomplete
    /// read set must check every path again.
    pub fn is_incomplete(&self) -> bool {
        self.incomplete.load(Ordering::Relaxed)
    }

    /// All failed lookups, including repeats and overflow, modulo the machine word.
    pub fn miss_count(&self) -> usize {
        self.missed.load(Ordering::Relaxed)
    }

    /// Missing hashes in recording order for [`Self::new`], or table order
    /// followed by any zero hash for [`Self::distinct`]. Read after writers stop.
    pub fn misses(&self) -> impl Iterator<Item = u64> + '_ {
        let n = if self.distinct {
            self.misses.len()
        } else {
            self.miss_count().min(self.misses.len())
        };
        self.misses[..n]
            .iter()
            .map(|m| m.load(Ordering::Relaxed))
            .filter(|&hash| !self.distinct || hash != 0)
            .chain(self.zero.load(Ordering::Relaxed).then_some(0))
    }

    /// The entry numbers read, in increasing order.
    pub fn numbers(&self) -> impl Iterator<Item = Number> + '_ {
        self.bits.iter().enumerate().flat_map(|(w, word)| {
            let mut bits = word.load(Ordering::Relaxed);
            core::iter::from_fn(move || {
                if bits == 0 {
                    return None;
                }
                let b = bits.trailing_zeros();
                bits &= bits - 1;
                Some((w * 64) as u32 + b)
            })
        })
    }

    /// The byte ranges that hold the data of the entries read, as (the file that holds it, offset
    /// from that file's start, length), in entry-number order: what a reader warms the page cache
    /// with.
    pub fn ranges<'i>(
        &'i self,
        image: &'i Image<'_>,
    ) -> impl Iterator<Item = (Holder, u64, u64)> + 'i {
        self.numbers()
            .filter_map(|n| image.entry(n).ok())
            .filter_map(|e: Entry<'_>| image.data_range(&e))
            .filter(|&(_, _, len)| len > 0)
    }
}

/// The hash a read set records for a missing normalised path, given in parts that join to it.
pub fn miss_hash(parts: &[&[u8]]) -> u64 {
    sip::hash(&sip::MISS_KEY, parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colliding_hashes_wrap_and_zero_is_never_lost() {
        let room = [AtomicU64::new(0), AtomicU64::new(0)];
        let reads = ReadSet::distinct(&[], &room);
        for hash in [1, 3, 0, 3, 1, 0] {
            reads.insert(hash);
        }
        assert!(reads.misses().eq([3, 1, 0]));
        assert!(!reads.is_incomplete());
        reads.insert(5);
        assert!(reads.is_incomplete());
        let empty = ReadSet::distinct(&[], &[]);
        empty.insert(1);
        assert!(empty.is_incomplete());
    }
}
