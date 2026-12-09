---
number: 0005
title: "Spike 2: gvx against ampoule's microVM on start, RAM, a 100,000-file read and a cargo build, recorded and not adopted"
type: decision
status: Proposed
date: 2026-12-09
amends: []
needs: [0001, 0003]
---
# ADR 0005: Spike 2: gvx against ampoule's microVM on start, RAM, a 100,000-file read and a cargo build, recorded and not adopted

Proposed on 2026-12-09.

## Context

[ADR 0001](0001-belljar-product.md) makes spike 2 the approach for Linux: gvx against ampoule's microVM, on start, RAM, a 100,000-file read and a `cargo build`. The step is recorded, not adopted. [ADR 0001](0001-belljar-product.md) already rejected gvx as the product's core, for its Go code, Seatbelt lockdown and gVisor memory model, and this spike measures that approach so the decision rests on numbers.

Spike 1 is a go ([ADR 0003](0003-spike-1-is-a-go.md)). Its start and RAM figures are not yet measured with the process-tree footprint that this spike uses (see the open questions), so this ADR makes no claim that belljar beats gvx.

## Decision

The measurements below are recorded in ledgerbook, in belljar's workspace, and gvx is not adopted. The specs are in `measurements/belljar/gvx-spike/` of the organisation repository, and each cell passed in every run.

**Setup.** gvx is `rungvx v0.38.10002026120701`, built from `github.com/gfire-sigs/gvx` and signed ad hoc with its own entitlements, on the `hvf` platform. ampoule is at commit `0372d87`. The machine is an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1. A warm-up run is excluded from each cell, and cells are interleaved.

**Results.** Each cell shows the median, the range in brackets, and the number of runs. Wall time and peak memory use both batches (n is 20 for the start and 10 for the read and build). The tree footprint is from the second batch only, since the first batch predates that observation.

| Measure | Cell | gvx | ampoule microVM | Verdict |
|---|---|---|---|---|
| Wall time | start, `true` | 22.7 ms (21.8–23.7) | 234.1 ms (215.8–264.0) | gvx faster; spreads do not overlap |
| Peak resident memory | start | 39.4 MiB (39.1–40.4) | 157.8 MiB (156.0–160.2) | gvx lower |
| Tree footprint | start (n = 10) | 15.5 MiB (14.1–18.3) | 127.1 MiB (124.2–129.1) | gvx lower; spreads do not overlap |
| Wall time | read of 100,000 files | 4,306 ms (4,271–5,161) | 6,912 ms (6,767–7,766) | gvx faster |
| Peak resident memory | read | 316 MiB (299–348) | 726 MiB (660–734) | gvx lower |
| Tree footprint | read (n = 5) | 286 MiB (278–305) | 690 MiB (675–705) | gvx lower; spreads do not overlap |
| Wall time | `cargo build --release` | 288 ms (280–328) | 562 ms (556–654) | gvx faster |
| Peak resident memory | build | 844 MiB (835–851) | 512 MiB (509–517) | gvx higher |
| Tree footprint | build (n = 5) | 468 MiB (467–473) | 481 MiB (481–488) | gvx lower by about 3%; spreads do not overlap |

The tree footprint is the sum of the physical footprint of the sandbox process and every process below it, sampled every 5 ms (sequester's ADR 0008), recorded as `tree_peak_footprint` (ledgerbook's ADR 0033). It is a lower bound. It is the measure to compare RAM with, because peak resident memory counts file-backed pages that the footprint does not, and it puts gvx's build above its tree figure.

**Batches,** in belljar's workspace: start `20261209T214349-8f2b` and `20261209T221337-db66`; read `20261209T214554-3bce` and `20261209T221341-e380`; build `20261209T214739-471c` and `20261209T221456-e0ac`.

**Limits of these numbers.** They are not a verdict on the approach.

- **The read cell is unequal.** ampoule copies the workspace before it runs, and that copy is in the time. gvx mounts it read-only, with no copy.
- **The build cell is not belljar's build.** It is a crate with no dependencies, built with gvx's `rust:alpine` image (version not pinned) on one side and ampoule's Rust 1.100.1 pack on the other. Step 5 is the build that counts.
- **The isolation is not the same.** gvx runs under its Seatbelt lockdown on the HVF platform; ampoule's microVM runs a guest kernel in its own VM runner. The numbers say nothing about which isolates better.
- **The tree figures differ in what they hold.** For gvx the tree is `rungvx` and whatever it starts, which was not checked separately. For the microVM it includes the separate VM runner. The microVM's build figure of 481 MiB matches ampoule's own report of its world peak, about 480 MiB.
- **A sample is 5 ms.** A process that starts and ends between two samples is missed.

## Consequences

- Step 2 is done. The approach is not adopted, as [ADR 0001](0001-belljar-product.md) says, and gvx is no candidate for the product's Linux path.
- The gvx figures are a reference that belljar's own start and RAM must be compared with, using the same tree measure. Until spike 1 is measured with `tree_peak_footprint`, no comparison with gvx is claimed.
- Step 3, the machine definition on Hypervisor.framework, is next.

## Alternatives considered

- **Adopt gvx for the Linux path now.** Rejected: [ADR 0001](0001-belljar-product.md) already rejects it for its Go code, its Seatbelt lockdown and its memory model. These numbers are faster on start and read, but they do not test those reasons, so they do not change the decision.
- **Compare RAM by peak resident memory only.** Rejected: it counts file-backed pages, and gave gvx a build figure of 844 MiB against a tree figure of 468 MiB.
- **Skip the spike and decide on spike 1 alone.** Rejected: [ADR 0001](0001-belljar-product.md) names step 2 as a recorded measurement, and the reference it gives is what spike 1 is judged against.

## Open questions

- Should spike 1's start and RAM be re-measured with `tree_peak_footprint`, so that they can be compared with the figures above? The owner decides; the cost is one spec run.
- Should the read and build cells be rerun on equal terms (no copy for the microVM, the same toolchain on both sides)? That changes the numbers, so it is a new measurement, not a correction of this one.
