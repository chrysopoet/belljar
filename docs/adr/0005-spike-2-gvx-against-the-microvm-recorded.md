---
number: 0005
title: "Spike 2: gvx against ampoule's microVM on start, RAM, a 100,000-file read and a cargo build, on first, equal and as-designed terms, recorded and not adopted"
type: decision
status: Approved
date: 2026-12-09
amends: []
needs: [0001, 0003]
---
# ADR 0005: Spike 2: gvx against ampoule's microVM on start, RAM, a 100,000-file read and a cargo build, on first, equal and as-designed terms, recorded and not adopted

Approved by the owner on 2026-12-10, once its open questions were closed. Proposed on 2026-12-09. On 2026-12-10 the owner merged into it the ADR that reran the read and the build on equal terms (the second sitting), and a third sitting answered that ADR's open questions: the build with the same libc on both sides, and the read in place against the read after a copy. The owner chose the terms of the comparison on 2026-12-10 (decision 2).

## Context

[ADR 0001](0001-belljar-product.md) makes spike 2 the approach for Linux: gvx against ampoule's microVM, on start, RAM, a 100,000-file read and a `cargo build`. The step is recorded, not adopted. [ADR 0001](0001-belljar-product.md) already rejected gvx as the product's core, for its Go code, Seatbelt lockdown and gVisor memory model, and this spike measures that approach so the decision rests on numbers.

Spike 1 is a go ([ADR 0003](0003-spike-1-is-a-go.md)). The figures here are the reference that belljar's own start, RAM, read and build are compared with.

## Decision

1. **gvx is not adopted.** Its figures are recorded in ledgerbook, in belljar's workspace, from the specs in `measurements/belljar/gvx-spike/` of the organisation repository. Every run of every cell passed.
2. **The terms of a comparison with belljar** (the owner, 2026-12-10):
   - **RAM** is compared by the process-tree footprint: `tree_peak_footprint`, the sum of the physical footprint of the sandbox process and every process below it, sampled every 5 ms (sequester's ADR 0008, ledgerbook's ADR 0033). It is a lower bound. A run shorter than a few samples is read by its exact peak footprint instead ([ADR 0006](0006-spike-3-the-machine-definition-on-hypervisor-framework.md)). Peak resident memory is not the measure: it counts file-backed pages that the footprint does not.
   - **The read** is compared with each product as it is designed. belljar reads in place ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md)), so it is compared with gvx reading in place and with the microVM with its copy, which ampoule always makes. The host's own read is the floor. The cell where every side copies is kept as a record.
   - **The build** is compared on the gnu target, glibc on both sides. The musl figures are a record.

**Setup.** gvx is `rungvx v0.38.10002026120701`, built from `github.com/gfire-sigs/gvx` and signed ad hoc with its own entitlements, on the `hvf` platform. ampoule is at commit `0372d87`. The machine is an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1. A warm-up run is excluded from each cell, and cells are interleaved. Each figure is the median, with the range in brackets.

### The first sitting (2026-12-09)

The specs are `start-spec.toml`, `read-spec.toml` and `build-spec.toml`. Wall time and peak memory use both batches (n is 20 for the start and 10 for the read and build). The process-tree footprint is from the second batch only, since the first predates that observation.

| Measure | Cell | gvx | ampoule microVM | Verdict |
|---|---|---|---|---|
| Wall time | start, `true` | 22.7 ms (21.8–23.7) | 234.1 ms (215.8–264.0) | gvx faster; spreads do not overlap |
| Peak resident memory | start | 39.4 MiB (39.1–40.4) | 157.8 MiB (156.0–160.2) | gvx lower |
| Process-tree footprint | start (n = 10) | 15.5 MiB (14.1–18.3) | 127.1 MiB (124.2–129.1) | gvx lower; spreads do not overlap |
| Wall time | read of 100,000 files | 4,306 ms (4,271–5,161) | 6,912 ms (6,767–7,766) | gvx faster |
| Peak resident memory | read | 316 MiB (299–348) | 726 MiB (660–734) | gvx lower |
| Process-tree footprint | read (n = 5) | 286 MiB (278–305) | 690 MiB (675–705) | gvx lower; spreads do not overlap |
| Wall time | `cargo build --release` | 288 ms (280–328) | 562 ms (556–654) | gvx faster |
| Peak resident memory | build | 844 MiB (835–851) | 512 MiB (509–517) | gvx higher |
| Process-tree footprint | build (n = 5) | 468 MiB (467–473) | 481 MiB (481–488) | gvx lower by about 3%; spreads do not overlap |

Batches: start `20261209T214349-8f2b` and `20261209T221337-db66`; read `20261209T214554-3bce` and `20261209T221341-e380`; build `20261209T214739-471c` and `20261209T221456-e0ac`.

Its read and build were not on equal terms. ampoule copied the workspace inside the timed run, and gvx read its mount with no copy. The build used gvx's `rust:alpine` (not pinned) on one side and ampoule's Rust 1.100.1 pack on the other.

### The second sitting: equal terms (2026-12-09)

- **Read** (`read-equal-spec.toml`, batch `20261209T225121-c3ea`, 5 runs a cell). Both cells copy the files inside the timed run: the microVM on the host, as ampoule always does, and gvx with `cp -r` inside its guest.
- **Build** (`build-equal-spec.toml`, batch `20261209T225252-7a21`, 5 runs a cell). A new crate, with `rust-toolchain.toml` pinning 1.100.1. gvx builds with `rust:1.100.1-alpine` (musl), ampoule with its Rust 1.100.1 pack and gcc 16.2.0 (gnu).

| Measure | Cell | gvx | ampoule microVM | Verdict |
|---|---|---|---|---|
| Wall time, read | both copy | 6,678 ms (6,610–7,180) | 6,694 ms (6,651–6,746) | the same; spreads overlap |
| Process-tree footprint, read | both copy | 937 MiB (921–947) | 719 MiB (714–730) | microVM lower; spreads do not overlap |
| Wall time, build | Rust 1.100.1 | 336 ms (332–351) | 602 ms (598–604) | gvx faster; spreads do not overlap |
| Process-tree footprint, build | Rust 1.100.1 | 483 MiB (479–485) | 512 MiB (510–518) | gvx lower by about 6%; spreads do not overlap |

With the copy on both sides, the read is no longer faster on gvx: the first sitting's gap was the copy. gvx's footprint is larger than the microVM's, because the copy lands in its guest's disk and is held while the read goes on.

### The third sitting: the same libc, and the read in place (2026-12-10)

**Build** (`build-gnu-spec.toml`, batch `20261209T235030-d756`, 5 runs a cell). The second sitting's crate and pinned toolchain. gvx's `rust:1.100.1` is Debian with glibc 2.41, on the target `aarch64-unknown-linux-gnu`, the same target as ampoule's pack.

| Cell | Wall time | Process-tree footprint |
|---|---|---|
| gvx, glibc (`rust:1.100.1`) | 239 ms (237–243) | 406 MiB (400–409) |
| gvx, musl (`rust:1.100.1-alpine`) | 350 ms (343–356) | 480 MiB (478–481) |
| microVM, glibc (ampoule's pack) | 614 ms (600–624) | 512 MiB (510–524) |

- **The libc matters.** On gvx, the musl build takes 46% longer than the glibc one, and holds 74 MiB more. The spreads do not overlap.
- **With the same libc, gvx builds in 0.39 of the microVM's time, with 21% less memory.** The spreads do not overlap.

**Read** (`read-place-spec.toml`, batch `20261209T235040-82e7`, 5 runs a cell). The same 100,000 files, read with `find | xargs cat`, in one sitting.

| Cell | Copy | Wall time | Process-tree footprint |
|---|---|---|---|
| macOS, no sandbox | none | 2,832 ms (2,785–2,905) | 6.1 MiB (6.1–6.1) |
| gvx | none: its read-only mount, in place | 4,124 ms (4,037–4,400) | 299 MiB (267–302) |
| gvx | `cp -r` into its guest's disk | 6,764 ms (6,422–7,304) | 931 MiB (930–945) |
| microVM | on the host, as ampoule always does | 6,836 ms (6,650–6,983) | 699 MiB (675–731) |

- **The copy costs gvx about 2.6 s and 630 MiB.** In place, gvx reads in 1.46 times the host's time.
- **With a copy on both sides, gvx and the microVM read in the same time:** the spreads overlap, as in the second sitting.

### Limits of these numbers

- **The isolation is not the same.** gvx runs under its Seatbelt lockdown on the HVF platform. ampoule's microVM runs a guest kernel in its own VM runner. The numbers say nothing about which isolates better.
- **The tree figures differ in what they hold.** For gvx, the tree is `rungvx` and whatever it starts, which was not checked separately. For the microVM, it includes the separate VM runner. The microVM's build figure of 481 MiB in the first sitting matches ampoule's own report of its world peak, about 480 MiB.
- **A sample is 5 ms.** A process that starts and ends between two samples is missed.
- **The build is a crate with no dependencies.** Step 5 is the build that counts.
- **The same cell differs between sittings,** such as the microVM's read at 690, 719 and 699 MiB. The figures are kept as recorded, each with its terms; none corrects another.

## Consequences

- Step 2 is done. gvx is not a candidate for the product's Linux path, as [ADR 0001](0001-belljar-product.md) says.
- **The reference figures for belljar** under decision 2:
  - start: the start comparison of [ADR 0006](0006-spike-3-the-machine-definition-on-hypervisor-framework.md), where gvx, the microVM and spike 3 start a world that runs nothing in one sitting;
  - read: gvx in place 4,124 ms and 299 MiB, the microVM 6,836 ms and 699 MiB, the host's floor 2,832 ms;
  - build: gvx with glibc 239 ms and 406 MiB, the microVM 614 ms and 512 MiB.
- A claim that belljar beats gvx is made only on these cells, with the same measures.

## Alternatives considered

- **Adopt gvx for the Linux path now.** Rejected: [ADR 0001](0001-belljar-product.md) already rejects it for its Go code, its Seatbelt lockdown and its memory model. These numbers are faster on start, on the read in place and on the build, but they do not test those reasons.
- **Compare RAM by peak resident memory.** Rejected: it counts file-backed pages, and gave gvx a build figure of 844 MiB against a tree figure of 468 MiB.
- **Compare the read only with a copy on every side.** Rejected by the owner: belljar reads in place by design, so that cell measures a cost belljar does not have.
- **Compare the build on musl.** Rejected: the libc alone changed gvx's build by 46%, so the sides must use the same one.
- **Change ampoule so that a run does not copy the workspace.** Rejected: the copy is ampoule's design (its ADR 0048 and the VM run's `--apply`), and changing it is ampoule's decision.
- **Use the host's Rust for both.** Rejected: gvx runs its command in a container, so the host's toolchain is not available to it.
- **Skip the spike and decide on spike 1 alone.** Rejected: [ADR 0001](0001-belljar-product.md) names step 2 as a recorded measurement, and the reference it gives is what belljar is judged against.

## Open questions

None.
