+++
id = "7vpb"
title = "The start gate amended to 71 us"
date = 2026-12-10
needs = ["zyq4", "8mp5", "cgxr", "ns8w"]
amends = ["zyq4"]
supersedes = []

[[claims]]
id = "c1"
text = "A world leaves no memory behind for the next world on the same platform"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"
+++
# ADR 7vpb: The start gate amended to 71 us

Approved by the owner on 2026-12-10, with the choice of released pages in [ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md).

## Context

[ADR zyq4](zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 1, set the start of a world on a kept VM at about 1.2 us, against 72 us for a new VM. The gate measured only the vCPU's reset. It did not include clearing the memory the previous world used, so it could not hold once a world's memory is cleared.

[ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md) measured the floor: a world that runs any program makes at least two VM exits, and the best start on the critical path with released pages is 70.8 us (batch `20261210T113219-2ca7`). The resident variant starts in 13.2 us, but holds 64 MiB while idle, and was rejected.

## Decision

1. **ADR zyq4's decision 1 gate is amended to the measured start of the chosen variant:** a world's start on the critical path, on a kept VM with the region kept and released after each world, is 71 us (median; 67 to 90 us), with the image checked once and the file kept open. The 1.2 us gate is not met and is replaced by this amendment.
2. **The back-to-back cost is recorded as a known cost:** 2.15 ms (2.06 to 2.27 ms) a world when worlds start with no gap (batch `20261210T113226-04a7`). It is not part of the start gate, because a world with a gap does not pay it.
3. **The clear is off the critical path,** except when the next world starts before the previous clear has ended. A world waits for the clear, so no world sees another's memory, as [ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md), decision 3, requires.
4. **ADR zyq4's other decisions stand,** including the 72 us a new VM costs, which is the comparison the design uses.
5. **The approved ADR bvk3 is not edited.** This ADR is its amendment.

## Consequences

- The start gate is 71 us on the critical path, and the walk gate (20 ms) is unchanged; the walk is about 15.6 ms.
- Idle host memory is 2.4 MB, which keeps ADR 4bc4's "an idle world costs nothing" and ADR x397's expectation 3 (minimal RAM).
- The original gate did not include the clear, so it could not hold once memory is cleared. The record keeps the 1.2 us figure as the missed target of ADR zyq4.

## Alternatives considered

- **Keep the original 1.2 us gate and record it as missed.** Accurate, but leaves the design without a gate it can meet.
- **The resident variant (13 us, 64 MiB idle).** Rejected: see ADR ns8w.
- **A smaller region.** [ADR cgxr](../4-data/cgxr-the-exact-reset-is-zeroing-the-whole-program-range.md), decision 4. It changes the machine definition, which is a separate decision.
