---
number: 0008
title: "Step 4a, measured: the walk misses its 20 ms gate, the footprint and damage gates are met, and the gaps are named"
type: piece
status: Approved
date: 2026-12-10
amends: [0007]
needs: [0004, 0007]
---
# ADR 0008: Step 4a, measured: the walk misses its 20 ms gate, the footprint and damage gates are met, and the gaps are named

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options.

## Context

[ADR 0007](0007-step-4a-a-static-program-reads-an-image.md) built step 4a and set three gates:

- the whole read of `ws-100000` in a world, median at most 20 ms;
- a 64 MiB image adds less than 1 MiB of footprint to the process;
- a damaged image is refused on the host.

This ADR records what was measured against them, and amends 0007 where the measurement changes what is true. It does not change 0007's decisions.

Measured with ledgerbook, measurement `belljar-step-4a-walk`, batch `20261210T014848-17fd`, 10 recorded runs, all passed. Each run is `belljar run --json` of a static program that reads the whole tree, timed by the sentry's own tick counter at 24 MHz.

| Gate | Result | Verdict |
|---|---|---|
| Whole read of `ws-100000`, median ≤ 20 ms | 757,096 ticks = **31.5 ms** (min 752,160, max 770,645 ticks) | **Missed** |
| 64 MiB image adds < 1 MiB footprint | Under 1 MiB, asserted by `tests/footprint.rs` (`task_info` `phys_footprint`). Not recorded in ledgerbook: the test prints text | Met; not yet in ledgerbook |
| Damaged image refused on the host | Structural damage (flipped magic) is refused with `ImageDamaged`. Content damage is not detected, see below | Met for structural damage only |

The 20 ms gate is 480,000 ticks. The walk makes about 400,000 calls, and each trap costs about 34 ns in the guest, so the trap floor alone is about 14 ms. The rest is the calls themselves and the image lookups.

The first measurement was 70 ms. In-guest timings located the cost: `openat` and `close` cost about 445 ns because the read set's atomics compiled to load-exclusive/store-exclusive loops, about 5× slower in the guest. Building the sentry with `-C target-feature=+lse` brought `openat`+`close` to about 84 ns and the walk to 31 ms. That change is in `crates/belljar-sentry/.cargo/config.toml`, with its reason.

## Decision

1. **The 20 ms gate is not met in step 4a, and this is recorded, not waived.** Step 4a is done when its reading half works and is measured. The gate moves to step 4b, where the batching and the memory decisions of [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) (1, 2, 4, 5, 7) are built and measured against it. Step 4b must show the walk at or under 20 ms, or propose a restated gate with a measured reason.
2. **Trap batching is not the lever on its own.** Ring-based batching reduces the cost of the trap's return path, not the number of traps. Step 4b must measure the trap count and the per-call cost separately before choosing: a vectored read, fewer `getdents` and `fstat` calls per entry, or a restated gate.
3. **Content damage is not detected by carboy's verification.** `carboy_fs::MappedImage::open` runs `verify()`, which checks the structure and not the file content against the digests. A flipped byte in a file's data is therefore not refused on the host. The belljar gate covers structural damage, which is what the test flips. This is a proposed ask for carboy: a verification mode that checks content digests, which belljar would call before a world starts. Until carboy has it, the gap is stated here and not covered.
4. **Path dependencies point at a carboy checkout outside the repository.** The crates use `carboy` and `carboy-fs` from `/tmp/carboy-main`, a worktree of carboy at main (c4743c9). A repository must not depend on a path outside itself, so this is a defect to fix before this step is merged: the dependency is switched to carboy's merged main, as a path dependency to `repos/carboy/src` or a git tag, once carboy's ADR 0010 build lands on main. The step is not merged until then.

## Consequences

- Step 4a is not done in the sense of 0007's gate table. Its reading works, its footprint and structural-damage gates are met, and its speed gate is open and moved to 4b.
- Two bugs were found by the tests written for this step, and are fixed with regression tests. A `getdents` buffer smaller than the next record returned 0, which callers read as the end of the folder; it now returns `EINVAL`, as Linux does. The sentry's slot array is larger for its largest variant; the lint is allowed on that enum, because the `no_std` sentry has no allocator to box it.
- The footprint gate has no ledgerbook measurement. The test prints the figure as text, and ledgerbook records only what a command prints as JSON. Either the test prints JSON, or the figure is recorded from `ledgerbook record` in the same way. This is open.
- Nothing measured here is on Linux or Windows. The hypervisor needs Hypervisor.framework on Apple silicon, so those systems are not verified in behaviour (see the chrysopoet compatibility principles).

## Alternatives considered

- **Restate the gate now, to 32 ms.** Rejected: a gate chosen after the result is not a gate. The gate stands, and 4b shows whether it can be met.
- **Blame the trap cost and stop.** Rejected: the trap floor is 14 ms of the 31 ms, and the rest is measured work in the sentry and the read set, which 4b can change.
- **Verify content in belljar.** Rejected for now: the image format and its digests belong to carboy, and a second reader of the digests would be a second rule for them.

## Open questions

None for step 4a. The open items above are assigned: the gate and trap count to 4b, the content digests to carboy, the path dependency to the merge, the footprint recording to the test.
