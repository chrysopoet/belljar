//! A profile of a world: where its vCPUs are, seen at an interval (ADR 0070).
//!
//! A host thread asks every vCPU that is in a run to stop, at each interval; the vCPU's own
//! thread, the only one that may read its registers, records its program counter and its
//! exception level, and runs on. No hypervisor in this module: the asking and the stopping are
//! given to it, so it is tested on every system.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// One place a world's vCPUs were seen, and how often.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// The program counter.
    pub pc: u64,
    /// The exception level: 0 the program, 1 the sentry.
    pub el: u8,
    /// How many times a vCPU was seen there.
    pub count: u64,
}

/// What the last world's sampler saw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profile {
    /// The interval asked for, in nanoseconds. The host's sleep may last longer.
    pub every_ns: u64,
    /// How many times the sampler woke, whether or not a vCPU was in a run.
    pub rounds: u64,
    /// The places seen, by program counter and then exception level.
    pub samples: Vec<Sample>,
}

/// The samples of one world, shared by its vCPUs' threads and the sampler's.
#[derive(Default)]
pub struct Samples {
    /// The slots whose vCPU is in a run now, a bit each.
    in_run: AtomicU64,
    /// The slots the sampler asked to stop and that have not recorded yet, a bit each.
    asked: AtomicU64,
    counts: Mutex<HashMap<(u64, u8), u64>>,
    rounds: AtomicU64,
    done: AtomicBool,
}

/// The bit of `slot` in a set of slots.
fn bit(slot: u32) -> u64 {
    1u64.checked_shl(slot).unwrap_or(0)
}

impl Samples {
    /// The vCPU of `slot` is about to run.
    pub fn enter(&self, slot: u32) {
        self.in_run.fetch_or(bit(slot), Ordering::AcqRel);
    }

    /// The vCPU of `slot` has returned from its run.
    pub fn leave(&self, slot: u32) {
        self.in_run.fetch_and(!bit(slot), Ordering::AcqRel);
    }

    /// Whether the sampler stopped the vCPU of `slot`; clears it. A stop for another reason (the
    /// world's end, a cancel) is not a sample.
    pub fn take_asked(&self, slot: u32) -> bool {
        self.asked.fetch_and(!bit(slot), Ordering::AcqRel) & bit(slot) != 0
    }

    /// Records a vCPU seen at `pc` in exception level `el`.
    pub fn record(&self, pc: u64, el: u8) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        *counts.entry((pc, el)).or_insert(0) += 1;
    }

    /// Tells the sampler to end at its next wake.
    pub fn end(&self) {
        self.done.store(true, Ordering::Release);
    }

    /// The sampler's loop: every `every`, until `end` or `ending`, asks the vCPUs that `running`
    /// gives (slot and vCPU) and that are in a run to stop, with `stop`.
    pub fn run(
        &self,
        every: Duration,
        ending: impl Fn() -> bool,
        running: impl Fn() -> Vec<(u32, u64)>,
        stop: impl Fn(&[u64]),
    ) {
        loop {
            std::thread::sleep(every);
            if self.done.load(Ordering::Acquire) || ending() {
                return;
            }
            self.rounds.fetch_add(1, Ordering::Relaxed);
            let in_run = self.in_run.load(Ordering::Acquire);
            let vcpus: Vec<u64> = running()
                .into_iter()
                .filter(|&(slot, _)| in_run & bit(slot) != 0)
                .map(|(slot, vcpu)| {
                    self.asked.fetch_or(bit(slot), Ordering::AcqRel);
                    vcpu
                })
                .collect();
            if !vcpus.is_empty() {
                stop(&vcpus);
            }
        }
    }

    /// What was seen, sorted by program counter and exception level.
    pub fn profile(&self, every: Duration) -> Profile {
        let counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let mut samples: Vec<Sample> = counts
            .iter()
            .map(|(&(pc, el), &count)| Sample { pc, el, count })
            .collect();
        samples.sort_by_key(|s| (s.pc, s.el));
        Profile {
            every_ns: every.as_nanos().min(u128::from(u64::MAX)) as u64,
            rounds: self.rounds.load(Ordering::Relaxed),
            samples,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn only_a_vcpu_in_a_run_is_asked_and_only_an_asked_stop_is_a_sample() {
        let samples = Arc::new(Samples::default());
        samples.enter(3);
        let stopped = Mutex::new(Vec::new());
        let rounds = AtomicU64::new(0);
        samples.run(
            Duration::from_micros(10),
            || rounds.fetch_add(1, Ordering::Relaxed) == 2,
            || vec![(0, 100), (3, 103)],
            |v| stopped.lock().unwrap().extend_from_slice(v),
        );
        // Two rounds: slot 3 is in a run each time, slot 0 never.
        assert_eq!(*stopped.lock().unwrap(), vec![103, 103]);
        assert!(!samples.take_asked(0));
        assert!(samples.take_asked(3));
        assert!(!samples.take_asked(3), "taken once");
        assert_eq!(samples.profile(Duration::from_micros(10)).rounds, 2);
    }

    #[test]
    fn a_vcpu_out_of_its_run_is_not_asked() {
        let samples = Samples::default();
        samples.enter(1);
        samples.leave(1);
        let n = AtomicU64::new(0);
        samples.run(
            Duration::from_micros(10),
            || n.fetch_add(1, Ordering::Relaxed) == 1,
            || vec![(1, 7)],
            |_| panic!("no vCPU is in a run"),
        );
        assert!(!samples.take_asked(1));
    }

    #[test]
    fn the_profile_counts_each_place_and_ends_when_told() {
        let samples = Samples::default();
        samples.record(0x4000_1000, 1);
        samples.record(0x4000_1000, 1);
        samples.record(0x4000_1000, 0);
        samples.record(0x10, 0);
        samples.end();
        samples.run(Duration::from_micros(1), || false, Vec::new, |_| {});
        let p = samples.profile(Duration::from_micros(50));
        assert_eq!(p.every_ns, 50_000);
        assert_eq!(p.rounds, 0, "ended before its first round");
        assert_eq!(
            p.samples,
            vec![
                Sample {
                    pc: 0x10,
                    el: 0,
                    count: 1
                },
                Sample {
                    pc: 0x4000_1000,
                    el: 0,
                    count: 1
                },
                Sample {
                    pc: 0x4000_1000,
                    el: 1,
                    count: 2
                },
            ]
        );
    }
}
