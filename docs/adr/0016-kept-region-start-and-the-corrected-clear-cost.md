---
number: 0016
title: "The kept-region start: 13 us on the critical path against the 1.2 us gate, a clear of 0.26 ms a world, and ADR 0015's figure corrected"
type: piece
status: Proposed
date: 2026-12-10
amends: [0015]
needs: [0004, 0012, 0013, 0014, 0015]
---
# ADR 0016: The kept-region start: 13 us on the critical path against the 1.2 us gate, a clear of 0.26 ms a world, and ADR 0015's figure corrected

Proposed by the AI model, for the owner's decision. Not approved: it asks the owner to choose between two costs (see Open questions).

## Context

The gate of [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 1, is a world's start of about 1.2 us on a kept VM. [ADR 0015](0015-the-exact-reset-is-zeroing-the-whole-program-range.md) recorded the start at 104 us and rejected an exact reset, because zeroing the 62 MiB program range "costs about 240 ms a world".

That figure is wrong. ADR 0015's table is in nanoseconds per zeroing, and 62 MiB at 3.9 us a MiB is about 240 us. ADR 0015's title ("about 4 ms") is also wrong. The owner asked for another try at the gate with the 64 MiB region kept.

The owner's instruction for this retry: any measure, the internet allowed, the 64 MiB region kept.

### What a world's start is made of

Measured with ledgerbook on one kept platform, the image checked once and the file kept open (batch `20261210T112059-c9d1`, 101 worlds, 5 repeats). Phases of the host's run (the table is the median):

| Phase | Median |
|---|---|
| Open the image and check its identity (the file kept open) | 0.5 us |
| Parse the program, keep the image, map the region's bytes | 0.2 us |
| Load the program and the tables into the region | 0.7 us |
| Set the vCPU's registers | 0.2 us |
| Run the guest to its end: two VM exits, and the guest's own work | 11.7 us |
| Clear the region after the world (not on the critical path) | 259 us |

The guest counted its own work between the start of the sentry and its exit: 26 to 61 ticks at 24 MHz, so 1.1 to 2.5 us. The rest of the guest's run, about 9 us, is the host's work around its two exits. Spike 1 measured a single boundary `hvc` at 729 ns ([spike 1, ADR 0003](0003-spike-1-is-a-go.md)).

### The candidates

Each row is the same start (the smallest program, `exit 42`), and the same image, on this Mac, in one spec per cell (ledgerbook, measurement `belljar-step-4b3-start`, 5 recorded runs each).

| Candidate | Critical path, median (range) | Clear off the critical path | Batch |
|---|---|---|---|
| A: a fresh 64 MiB region each world (as now), the image checked once | 76.5 us (75 to 87) | none | `20261210T112058-f7c5` |
| B: the region kept mapped in the VM, cleared after each world | 23.0 us (22 to 25) | 266 us (257 to 311) | `20261210T112058-591a` |
| C: B, and the image file kept open between worlds | 13.2 us (13.1 to 13.7) | 259 us (259 to 266) | `20261210T112059-c9d1` |

The phase breakdown shows the cause of A's cost. A fresh region costs about 10 us to open the image (a path lookup each world), the first touch of each page of the new region, and about 55 us to unmap and free it (`hv_vm_unmap` and `munmap`). B and C keep the region, so they pay neither.

Options rejected by measurement:
- **Skip the clear (B without it).** Not correct: the next world could read what the last wrote. Run only to see whether the clear evicts the sentry's code from cache. It does not: the guest's run is 12 to 23 us either way.
- **Exact reset from the sentry's record.** ADR 0015 rejected it: the program may write its whole range. Clearing the whole range is the same 0.26 ms as the clear in B and C.

## Decision

1. **ADR 0015's figure is corrected.** Clearing the whole 62 MiB program range costs 259 us a world (batch `20261210T112059-c9d1`, measured directly, not extrapolated), not 240 ms. ADR 0015's title and its decision 1 rest on the wrong figure. This ADR reopens decision 1 of ADR 0015 for the owner's decision; ADR 0015 is not edited.

2. **The gate of 1.2 us is recorded as missed.** The best measured critical path is 13.2 us (candidate C), 11 times the gate. The gate is not restated.

3. **The floor.** A world that runs any program makes at least two VM exits. A boundary `hvc` costs about 0.7 us each round trip (spike 1), and the vCPU's registers are set before every run. So a world's run cannot be much below about 2 us, and the 1.2 us gate would need a world with no run at all. Candidate C's remaining 11 us is host-side work around the exits, not the guest's own work (1 to 2.5 us). Reducing it is a question of the exits and the run path, which this ADR does not change.

4. **The owner decides between two costs.** Candidate C moves the critical path from 76 us to 13 us, and adds 0.26 ms of host work for each world's clear. If the clear runs on a background thread, the critical path is the 13 us, and the clear's cost is the host's CPU, about 3,800 worlds a second on one core. If the clear runs on the same thread, the start is 0.27 ms. The guarantee does not change: a world sees only zeroed memory, because the next world waits for the clear to finish (ADR 0014, decision 2).

5. **Not built.** This ADR changes no code. The scratch instrumentation that produced the measurements is kept as a patch, not merged (`measurements/belljar/step-4b3/phases.patch` in the organisation's repository, uncommitted).

## Consequences

**Positive**
- The 0.26 ms clear is measured, so the claim that a clear is too costly is replaced by a number.
- The candidates' costs are split into the critical path and the background, as the directive asked.

**Negative**
- ADR 0014's fresh region would be replaced by a kept region with a clear. Its guarantee holds, but the mechanism is new.
- If the owner keeps the 0.26 ms clear on the same thread, a world costs 3.5 times what it costs now.

## Alternatives considered

- **Keep candidate A.** No code change; 76 us a world, no background cost. Its cost is the image check and the region's unmap and free.
- **A pool of regions prepared ahead, mapped and cleared in the background.** Not measured: candidate C already has the region kept, and a pool of several would multiply the clear's cost by the pool's size. Could be measured if the owner wants more than one world at a time.
- **Shrink the region.** ADR 0015 decision 4. It would lower the clear in proportion to the region's size, and changes the machine definition, which is the owner's decision.

## Open questions

- **Owner decision:** accept candidate C with the clear on a background thread (13 us on the critical path, 0.26 ms of host CPU a world), or on the same thread (0.27 ms a world), or keep candidate A (76 us a world, no clear). The AI model recommends C on a background thread: it is 5.8 times faster on the critical path, its clear is measured, and the guarantee holds. This question is for the owner, so this ADR stays Proposed.
