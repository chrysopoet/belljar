---
number: 0017
title: "The start gate amended: a world's start on the critical path is 71 us with the kept region and released pages, not 1.2 us"
type: piece
status: Approved
date: 2026-12-10
amends: [0004]
needs: [0004, 0014, 0015, 0016]
---
# ADR 0017: The start gate amended: a world's start on the critical path is 71 us with the kept region and released pages, not 1.2 us

Approved by the owner on 2026-12-10, with the choice of released pages in [ADR 0016](0016-kept-region-start-and-the-corrected-clear-cost.md).

## Context

[ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 1, set the start of a world on a kept VM at about 1.2 us, against 72 us for a new VM. The gate measured only the vCPU's reset. It did not include clearing the memory the previous world used, so it could not hold once a world's memory is cleared.

[ADR 0016](0016-kept-region-start-and-the-corrected-clear-cost.md) measured the floor: a world that runs any program makes at least two VM exits, and the best start on the critical path with released pages is 70.8 us (batch `20261210T113219-2ca7`). The resident variant starts in 13.2 us, but holds 64 MiB while idle, and was rejected.

## Decision

1. **ADR 0004's decision 1 gate is amended to the measured start of the chosen variant:** a world's start on the critical path, on a kept VM with the region kept and released after each world, is 71 us (median; 67 to 90 us), with the image checked once and the file kept open. The 1.2 us gate is not met and is replaced by this amendment.
2. **The back-to-back cost is recorded as a known cost:** 2.15 ms (2.06 to 2.27 ms) a world when worlds start with no gap (batch `20261210T113226-04a7`). It is not part of the start gate, because a world with a gap does not pay it.
3. **The clear is off the critical path,** except when the next world starts before the previous clear has ended. A world waits for the clear, so no world sees another's memory, as [ADR 0016](0016-kept-region-start-and-the-corrected-clear-cost.md), decision 3, requires.
4. **ADR 0004's other decisions stand,** including the 72 us a new VM costs, which is the comparison the design uses.
5. **The approved ADR 0004 is not edited.** This ADR is its amendment.

## Consequences

- The start gate is 71 us on the critical path, and the walk gate (20 ms) is unchanged; the walk is about 15.6 ms.
- Idle host memory is 2.4 MB, which keeps ADR 0001's "an idle world costs nothing" and ADR 0003's expectation 3 (minimal RAM).
- The original gate did not include the clear, so it could not hold once memory is cleared. The record keeps the 1.2 us figure as the missed target of ADR 0004.

## Alternatives considered

- **Keep the original 1.2 us gate and record it as missed.** Accurate, but leaves the design without a gate it can meet.
- **The resident variant (13 us, 64 MiB idle).** Rejected: see ADR 0016.
- **A smaller region.** [ADR 0015](0015-the-exact-reset-is-zeroing-the-whole-program-range.md), decision 4. It changes the machine definition, which is a separate decision.

## Open questions

None.
