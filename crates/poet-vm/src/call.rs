//! Host observations for a single tool call. Use a fresh world and layer per call.
use crate::{Error, Outcome, ReadSummary, Snapshot};

/// Evidence from the sole owner that triggered cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Trigger {
    /// No more specific evidence.
    Cancel,
    /// The caller's deadline fired.
    Deadline,
    /// The host enforced a resource limit.
    Quota,
    /// Each worker waits indefinitely for the indexed worker alone.
    /// Include every worker, with no external wake source.
    ClosedWait(Closed),
}

/// Evidence that every worker depends on a member of its own wait set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Closed(());

impl Trigger {
    /// Validate a closed wait graph. Each entry is the sole worker that could
    /// unblock that position. Missing, timed or external waits must be None.
    pub fn waits(owners: &[Option<usize>]) -> Self {
        if !owners.is_empty()
            && owners
                .iter()
                .all(|owner| owner.is_some_and(|i| i < owners.len()))
        {
            Self::ClosedWait(Closed(()))
        } else {
            Self::Cancel
        }
    }
}

/// Why this call stopped or paused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stop {
    /// The program returned this status.
    Exit(i32),
    /// A snapshot paused for standard input.
    Input,
    /// A closed set of indefinite waits.
    Deadlock,
    /// Memory or a host quota ran out.
    Quota,
    /// The host cancelled at its deadline.
    Timeout,
    /// A cancellation with no more precise cause.
    Cancelled,
    /// Another error. Preserve the platform error separately.
    Failed,
}

impl Stop {
    /// Only a cancellation can take its reason from the cancelling owner.
    pub fn error(error: &Error, trigger: Trigger) -> Self {
        match error {
            Error::Cancelled => match trigger {
                Trigger::Cancel => Self::Cancelled,
                Trigger::Deadline => Self::Timeout,
                Trigger::Quota => Self::Quota,
                Trigger::ClosedWait(_) => Self::Deadlock,
            },
            Error::OutOfMemory { .. } => Self::Quota,
            _ => Self::Failed,
        }
    }

    /// The platform returned a snapshot at a request for input.
    pub fn paused(_: &Snapshot) -> Self {
        Self::Input
    }
}

/// A completed call's image observations. No paths or file contents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Files {
    /// Observed entries and lookup misses, possibly incomplete.
    reads: ReadSummary,
    /// Net changed paths in a verified fresh layer. None if unavailable.
    writes: Option<u64>,
    revision: [u8; 32],
    status: i32,
}

impl Files {
    /// Observed reads and misses, including the original overflow flag.
    pub fn reads(&self) -> ReadSummary {
        self.reads
    }

    /// Net changed paths if a complete write count was available.
    pub fn writes(&self) -> Option<u64> {
        self.writes
    }

    /// Bind one outcome to its actual input digest and fresh layer count.
    pub fn new(out: &Outcome, revision: [u8; 32], writes: Option<u64>) -> Self {
        Self {
            reads: out.reads,
            writes,
            revision,
            status: out.status,
        }
    }

    /// Exit is authoritative even when a deadline races completion.
    pub fn stop(&self) -> Stop {
        Stop::Exit(self.status)
    }

    /// Require a verified refreshed image. Unknown revisions fail closed.
    pub fn complete_for(&self, refreshed: Option<[u8; 32]>) -> bool {
        refreshed == Some(self.revision) && !self.reads.incomplete && self.writes.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_alone_never_proves_deadlock_or_timeout() {
        let cancelled = |trigger| Stop::error(&Error::Cancelled, trigger);
        assert_eq!(cancelled(Trigger::Deadline), Stop::Timeout);
        assert_eq!(cancelled(Trigger::Quota), Stop::Quota);
        assert_eq!(
            cancelled(Trigger::waits(&[Some(1), Some(0)])),
            Stop::Deadlock
        );
        for owners in [&[][..], &[Some(0), None], &[Some(1)]] {
            assert_eq!(cancelled(Trigger::waits(owners)), Stop::Cancelled);
        }
        assert_eq!(
            Stop::error(&Error::OutOfMemory { limit: 1 }, Trigger::Deadline),
            Stop::Quota
        );
        assert_eq!(
            Stop::error(&Error::NoPlatform, Trigger::Deadline),
            Stop::Failed
        );
    }
}
