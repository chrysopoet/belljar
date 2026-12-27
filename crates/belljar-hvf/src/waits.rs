//! Host wait intervals for one bounded operation. No guest values or paths.
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Which host handler ran. A handler can return immediately.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// Capture at a blocking stdin read, excluding subsequent time in storage.
    Input,
    /// Waiting on the sentry's file lock word.
    Lock,
    /// Waiting on a boundary stream.
    Link,
    /// Another wait word, without a proven cause.
    Unknown,
}

/// One interval relative to dispatch on the host monotonic clock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Interval {
    /// Handler entered.
    pub start: Duration,
    /// Handler left, including cancellation.
    pub end: Duration,
    /// Evidence available at entry.
    pub cause: Cause,
}

/// Observations, including time after the parent's remaining budget.
#[derive(Debug)]
pub struct Report {
    /// Caller-provided operation identifier.
    pub operation: u64,
    /// Dispatch through return, including setup and cleanup.
    pub elapsed: Duration,
    /// Time outside the supplied parent limit. Already included in elapsed.
    pub overrun: Duration,
    /// Handler intervals sorted by start. Concurrent workers may overlap.
    pub intervals: Vec<Interval>,
    /// Union of recorded intervals across workers.
    pub covered: Duration,
    /// Time outside that union, including execution and unknown causes.
    pub other: Duration,
    /// More than 4096 intervals finished. Coverage is a lower bound.
    pub truncated: bool,
}

#[derive(Default)]
struct Log {
    intervals: Vec<Interval>,
    truncated: bool,
}

pub(crate) struct Trace {
    start: Instant,
    log: Mutex<Log>,
}

impl Trace {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            log: Mutex::default(),
        }
    }

    pub(crate) fn enter(&self, cause: Cause) -> Guard<'_> {
        Guard {
            trace: self,
            start: self.start.elapsed(),
            cause,
        }
    }

    pub(crate) fn finish(self, operation: u64, limit: Duration) -> Report {
        let elapsed = self.start.elapsed();
        let Log {
            mut intervals,
            truncated,
        } = self.log.into_inner().unwrap_or_else(|e| e.into_inner());
        intervals.sort_unstable_by_key(|i| i.start);
        let covered = union(&intervals);
        Report {
            operation,
            elapsed,
            overrun: elapsed.saturating_sub(limit),
            intervals,
            covered,
            other: elapsed - covered,
            truncated,
        }
    }
}

fn union(sorted: &[Interval]) -> Duration {
    let mut through = Duration::ZERO;
    let mut covered = Duration::ZERO;
    for interval in sorted {
        covered += interval.end.saturating_sub(through.max(interval.start));
        through = through.max(interval.end);
    }
    covered
}

pub(crate) struct Guard<'a> {
    trace: &'a Trace,
    start: Duration,
    cause: Cause,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let end = self.trace.start.elapsed();
        let mut log = self.trace.log.lock().unwrap_or_else(|e| e.into_inner());
        if log.intervals.len() < 4096 {
            log.intervals.push(Interval {
                start: self.start,
                end,
                cause: self.cause,
            });
        } else {
            log.truncated = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_and_concurrent_waits_share_time_and_overflow_is_visible() {
        let span = |a, b| Interval {
            start: Duration::from_secs(a),
            end: Duration::from_secs(b),
            cause: Cause::Unknown,
        };
        assert_eq!(
            union(&[span(1, 6), span(2, 3), span(4, 8), span(10, 11)]),
            Duration::from_secs(8)
        );
        let trace = Trace::new();
        for _ in 0..4097 {
            drop(trace.enter(Cause::Unknown));
        }
        let report = trace.finish(7, Duration::ZERO);
        assert!(report.truncated);
        assert_eq!(report.intervals.len(), 4096);
        assert_eq!(report.overrun, report.elapsed);
        assert_eq!(report.covered + report.other, report.elapsed);
    }
}
