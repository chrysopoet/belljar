+++
id = "k9k5"
title = "A move copies only the spans in use"
date = 2026-12-12
needs = ["pae9", "2f5m", "me7t"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A record copied over a larger one behaves as its source, with the source's spans, break and count and no span of the old record left"
check = "test crates/belljar-linux/src/heap.rs::a_copy_over_a_larger_record_behaves_as_its_source"
+++
# ADR k9k5: A move copies only the spans in use

## Context

The sentry answers a call in the address space of the calling process ([ADR pae9](../3-interfaces/pae9-processes-vfork-wait4-and-an-address-space-each.md)). Only one space's record of the program's memory, its `Heap`, is loaded in the sentry at a time. The others are kept in the records' block ([ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md)). When a call comes from another space than the call before, `enter_process` swapped the loaded record with its place in the block, then swapped the record of the new space in. A `Heap` is 8,272 bytes, mostly its 512 spans, so each move read and wrote about 33 KB under the sentry's lock.

ADR k2q7's alternative 2 asks for the lock to be held for less. Measured on 2026-12-12, on carboy's cold build in a world:

- **A profile of the sentry** ([ADR v64m](../6-quality/v64m-a-worlds-program-counters-sampled-for-a-profile.md), with `--layer`, 100 µs, about 14,400 samples of the sentry) found 72 % of them spinning for the lock, in `sentry_svc`, `sentry_abort` and `signal_due`. Of the rest, the work done while holding it, the largest parts were `memcpy` (about 1,090 samples), zeroing (about 1,050) and `enter_process`'s two swap loops (about 930).
- **The counts** ([ADR me7t](../6-quality/me7t-the-sentrys-counts-of-a-run-kept-by-a-profile-build.md)), with two new ones, `space_switches` and `space_switch_ticks`, show that almost half the calls change space: 62,507 moves of 131,975 lock takes, which took 3.96 M ticks of the 14.0 M the lock was held (28 %). These are the medians of ledgerbook `belljar-step-6v-profile`, batch `20261212T104925-a8fb`, cell `head`.

## Decision

1. **A move copies, and only the spans in use.** `Heap::copy_from` copies the record's bounds, its stack, its count and its first `count` spans. `enter_process` copies the loaded record into its place in the block, then copies the new space's record out of its place. A move costs the two processes' mappings, which neighbours merge into a few dozen spans, not two whole records twice.
2. **The spans past `count` are never read.** Every path of `Heap` reads `spans[..count]`, so what a record held past its count stays and does no harm. A unit test copies a small record over a larger one and checks that it behaves as its source.
3. **The record left in place for the loaded space is not read** while that space is loaded. It is written over when the space is left. A `fork`'s child record is made with the same copy.
4. **The counts name the moves.** `space_switches` and `space_switch_ticks`, with `signal_checks` (the times the lock is taken only to ask whether a signal is due), are in the counts table, the schema and `run --json` of a counts build. They were added in their own commit before this change, so this ADR's before and after both have them.

### Criteria

- The ticks of the moves fall by at least 80 %, with the spreads apart.
- The lock's held ticks fall, and the counts of everything else (faults, copies, lock takes) stay the same.
- carboy's cold build in a world is no slower than before (median), and 100 % of the builds pass.
- The tests pass, including the hypervisor's tests of processes, forks and `execve`, which move between spaces.

### Results

Measured with ledgerbook on the machine of [ADR me7t](../6-quality/me7t-the-sentrys-counts-of-a-run-kept-by-a-profile-build.md). The machine was not quiet: another session's builds ran at times (load average 5 to 12).

- **The moves, met.** `belljar-step-6v-profile`, batch `20261212T104925-a8fb`, 5 interleaved runs of each counts build: 137,457 ticks (122,725–179,137) against 3,962,435 (3,306,417–4,088,417). That is 96.5 % less, and `ledgerbook compare` gives the spreads apart. The moves themselves are 55,867 against 62,507: a count that follows the build's scheduling.
- **The lock's held ticks, met in the median, within the noise.** 10.7 M ticks (8.75–17.3 M) against 14.0 M (12.8–15.2 M), 24 % less. The time waited for it is 40.7 M (25.4–91.2 M) against 49.3 M (43.3–63.8 M). Both spreads overlap. Lock takes (132,014 against 131,975), faults (22,978 against 22,979), layer copies (167) and page copies (21,064) are unchanged.
- **The build, met in the median, within the noise.** `belljar-step-6v-gate`, batch `20261212T105026-1dc4`, 10 interleaved runs of each normal build: 2,260 ms (1,879–2,929) against 2,564 ms (1,959–3,323) before, and 2,574 ms (2,083–3,217) on the host in the same sitting. All 30 builds passed. The host's own spread shows how noisy the machine was. ADR 7mfs's quiet-machine record was 1,945 ms for the host.
- **Tests, met.** `cargo test --workspace` passes, with the hypervisor's tests of processes, forks, `execve` and low programs. The new unit test is `heap::tests::a_copy_over_a_larger_record_behaves_as_its_source`.

### Not verified

- A build faster than the host's with the spreads apart. The machine was not quiet, so ADR k2q7's speed criterion stays open.
- Programs with hundreds of mappings in each process. There a move still copies them all, though still at most one record each way, not two swaps.
- Windows and Linux behaviour: the change is portable code, checked by `crosscheck` (the Linux tests pass in an arm64 container; the Windows build lints and its tests pass under Wine), not on Windows.

## Consequences

**Positive**

- The largest single part of the lock's held time that is not memory work is gone. A build with many processes, such as cargo running rustc, gcc and the linker, pays per move what its processes map.

**Negative**

- A record in the block may hold stale spans past its count. That is safe only while every path reads `spans[..count]`, which the unit test and the code's one way of reading spans keep.

## Alternatives considered

- **Keep each record in place, and have the sentry name the loaded one by its index.** No copy at all. Rejected for now: a `Heap`'s methods take the memory (`&mut M`) alongside the record, and the records live in that memory's block, so the record and the memory would be borrowed at once. The memory trait's records would have to move out of `Memory` into the sentry's own state. With 137 k ticks left, against 10.7 M held, that change saves too little.
- **A dirty flag, so a record that no call changed is not copied back.** It saves the copy out on most moves, since most calls (`read`, `openat`, `write`) change no mapping. Rejected for now for the same reason: what remains is about 1 % of the held time.
- **Swap only the spans in use.** It does the same work as two copies, with more code.
