//! The batch of host pages a world's writes touched, remapped in one call (ADR 0022).
//!
//! This is the decision of when a remap is made, and it holds no platform call, so it is tested on
//! every system. The platform makes the remap, and only where the guest is stopped.

use crate::layout::HOST_PAGE;

/// The span a batch is remapped in once it reaches this size (ADR 0022, decision 1).
pub const REMAP_BATCH: usize = 256 << 10;

/// A span of the region that the platform remaps: an offset from the region's start, and a length.
/// Both are whole host pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    /// The offset of the first page, from the start of the region.
    pub start: usize,
    /// The length in bytes.
    pub len: usize,
}

/// The host pages that writes touched since the last remap. A touch returns the span to remap when
/// the span reaches [`REMAP_BATCH`]; [`TouchedBatch::take`] returns what is left at the end.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TouchedBatch {
    start: usize,
    end: usize,
}

impl TouchedBatch {
    /// Adds the host pages of `[at, at + len)` in a region of `region_len` bytes to the batch. It
    /// returns the span to remap now, if the batch has reached [`REMAP_BATCH`], and empties the
    /// batch. A write of no bytes, or one outside the region, touches nothing.
    pub fn touch(&mut self, at: usize, len: usize, region_len: usize) -> Option<Span> {
        let (start, end) = pages(at, len, region_len)?;
        if self.end == self.start {
            (self.start, self.end) = (start, end);
        } else {
            self.start = self.start.min(start);
            self.end = self.end.max(end);
        }
        if self.end - self.start >= REMAP_BATCH {
            return self.take();
        }
        None
    }

    /// Empties the batch, and returns its span if it held anything.
    pub fn take(&mut self) -> Option<Span> {
        if self.end > self.start {
            let span = Span {
                start: self.start,
                len: self.end - self.start,
            };
            (self.start, self.end) = (0, 0);
            return Some(span);
        }
        None
    }
}

/// The whole host pages that `[at, at + len)` covers, clamped to the region.
fn pages(at: usize, len: usize, region_len: usize) -> Option<(usize, usize)> {
    let page = HOST_PAGE as usize;
    if len == 0 {
        return None;
    }
    let start = at & !(page - 1);
    let end = at.checked_add(len)?.checked_add(page - 1)? & !(page - 1);
    let end = end.min(region_len);
    (end > start).then_some((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: usize = HOST_PAGE as usize;
    const REGION: usize = 64 << 20;

    #[test]
    fn writes_below_the_batch_size_remap_nothing() {
        let mut batch = TouchedBatch::default();
        for i in 0..(REMAP_BATCH / PAGE - 1) {
            assert_eq!(batch.touch(i * PAGE, 8, REGION), None, "write {i}");
        }
        assert_eq!(batch.take().map(|s| s.len), Some(REMAP_BATCH - PAGE));
    }

    #[test]
    fn the_batch_is_remapped_once_it_reaches_the_batch_size() {
        let mut batch = TouchedBatch::default();
        assert_eq!(batch.touch(0, REMAP_BATCH - PAGE, REGION), None);
        let span = batch
            .touch(REMAP_BATCH, 1, REGION)
            .expect("the batch is full");
        assert_eq!(
            span,
            Span {
                start: 0,
                len: REMAP_BATCH + PAGE
            }
        );
        assert_eq!(batch.take(), None, "the batch was emptied");
    }

    #[test]
    fn a_single_write_of_the_batch_size_is_remapped_at_once() {
        let mut batch = TouchedBatch::default();
        let span = batch
            .touch(PAGE, REMAP_BATCH, REGION)
            .expect("one full batch");
        assert_eq!(
            span,
            Span {
                start: PAGE,
                len: REMAP_BATCH
            }
        );
    }

    #[test]
    fn writes_far_apart_share_one_span() {
        let mut batch = TouchedBatch::default();
        assert_eq!(batch.touch(0, 8, REGION), None);
        // The span is the first page to the last, with everything between them, so it is full
        // at once: the batch remaps it whole.
        let span = batch
            .touch(4 * REMAP_BATCH, 8, REGION)
            .expect("the span is full");
        assert_eq!(
            span,
            Span {
                start: 0,
                len: 4 * REMAP_BATCH + PAGE
            }
        );
        assert_eq!(batch.take(), None);
    }

    #[test]
    fn take_returns_what_is_left_once() {
        let mut batch = TouchedBatch::default();
        assert_eq!(batch.take(), None, "nothing touched");
        batch.touch(PAGE, 1, REGION);
        assert_eq!(
            batch.take(),
            Some(Span {
                start: PAGE,
                len: PAGE
            })
        );
        assert_eq!(batch.take(), None);
    }

    #[test]
    fn spans_are_whole_pages_and_stay_in_the_region() {
        let mut batch = TouchedBatch::default();
        batch.touch(PAGE + 5, 3, REGION);
        assert_eq!(
            batch.take(),
            Some(Span {
                start: PAGE,
                len: PAGE
            })
        );
        batch.touch(REGION - 4, 100, REGION);
        assert_eq!(
            batch.take(),
            Some(Span {
                start: REGION - PAGE,
                len: PAGE
            })
        );
    }

    #[test]
    fn an_empty_or_outside_write_touches_nothing() {
        let mut batch = TouchedBatch::default();
        assert_eq!(batch.touch(0, 0, REGION), None);
        assert_eq!(batch.touch(REGION, 8, REGION), None);
        assert_eq!(batch.take(), None);
    }

    #[test]
    fn an_overflowing_write_touches_nothing() {
        let mut batch = TouchedBatch::default();
        assert_eq!(batch.touch(usize::MAX - 2, 8, REGION), None);
        assert_eq!(batch.take(), None);
    }
}
