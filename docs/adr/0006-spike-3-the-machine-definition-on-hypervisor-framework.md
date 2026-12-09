---
number: 0006
title: "Spike 3: the machine definition on Hypervisor.framework: a 4 KiB granule and masked ID registers, checked from inside the guest"
type: decision
status: Proposed
date: 2026-12-09
amends: []
needs: [0001, 0003, 0005]
---
# ADR 0006: Spike 3: the machine definition on Hypervisor.framework: a 4 KiB granule and masked ID registers, checked from inside the guest

Proposed on 2026-12-09.

## Context

[ADR 0001](0001-belljar-product.md) makes spike 3 step 3: on Hypervisor.framework, a guest with 4 KiB pages and masked ID registers, checked from inside. Its result is which rows of the machine definition the hypervisor allows, and the definition drops a row it does not allow. The rows that spike 3 tests are "Page size" (one size, 4 KiB) and "CPU features" (masked ID registers) in the definition's table.

Spike 1 ([ADR 0003](0003-spike-1-is-a-go.md)) already runs its guest with a 4 KiB granule, so the page-size row is partly shown. Masking was not tested.

## Decision

**Measured.** The probe is `measurements/belljar/spike-3/` of the organisation repository, recorded in ledgerbook as `belljar-spike-3-idregs` (batch `20261209T222546-c0bd`, three runs per row). The guest reads its six ID registers through the sentry, at EL1, and the host sets each row's masks on the vCPU before the first instruction. Every row was run in its own VM.

| Row | Mask on the host | Set status | What the guest reads | Allowed |
|---|---|---|---|---|
| `baseline` | none | none | the host's values | yes (no mask) |
| `atomics` | ID_AA64ISAR0 LSE cleared | 0 | the masked value | yes |
| `crc32` | ID_AA64ISAR0 CRC32 cleared | 0 | the masked value | yes |
| `aes` | ID_AA64ISAR0 AES cleared | 0 | the masked value | yes |
| `sha2` | ID_AA64ISAR0 SHA2 cleared | 0 | the masked value | yes |
| `sve` | ID_AA64PFR0 SVE cleared | 0 | unchanged: the host has no SVE | yes, a no-op here |
| `sve-claim` | ID_AA64PFR0 SVE set to 1 | 0 | SVE set to 1 | yes |

- **Page size, 4 KiB.** In all 21 runs the guest read ID_AA64MMFR0_EL1 with TGran4 at 0, which means it may use 4 KiB granules, and it ran its own tables with a 4 KiB granule to exit. The host's own page size was not measured, so the claim is about the guest's granule.
- **CPU features.** The hypervisor accepted every set, and the guest read back exactly the value it was given. Masking can clear a feature the host has. It also accepted a feature the host lacks: SVE was claimed and the guest read it. No SVE instruction was run, so the claim is not known to be usable.
- **No row was dropped.** Each row the definition names for this spike is allowed.

**Spike 1 with the tree figure.** Spike 1's start was re-measured with `tree_peak_footprint` (ledgerbook `belljar-spike-1-start`, batch `20261209T222238-6d02`, ten runs a cell). The process-VM took 114.1 ms (113.7–115.0) with a tree of 2.08 MiB. The microVM took 243.7 ms (219.0–271.3) with a tree of 126.8 MiB (124.8–129.9). Against spike 2's gvx start, 22.7 ms with a tree of 15.5 MiB ([ADR 0005](0005-spike-2-gvx-against-the-microvm-recorded.md)), spike 1 holds less memory, about seven times less, and takes longer to start. The two starts are not the same work: spike 1's guest makes 1,100,000 system calls, and gvx ran `true`, so the start time is not compared here.

**Decision for the definition:**

1. The page-size row keeps one size, 4 KiB, for the guest. It is the size the probe ran under.
2. The CPU-features row may mask a feature with a clear, as the probe did for the four ISAR0 fields and SVE. It does not claim a feature the guest has not run. `sve-claim` is allowed by the hypervisor, but the definition does not use it until a run that executes the feature is measured.
3. No row is dropped in this spike.

## Consequences

- Step 3 is done as a spike. The definition's table gains the masks above as its CPU-features rows, with the claim left out until it is measured.
- The start-time comparison of spike 1 against gvx needs a guest that runs `true`-equivalent work, so that the workloads match. That is a new measurement.
- Step 4, static programs over an image, is next, as [ADR 0001](0001-belljar-product.md) orders the steps.

## Alternatives considered

- **Claim SVE, so that programs that test for it run.** Rejected for now: the hypervisor accepts the claim, but nothing ran the feature, so it is an untested promise to the guest.
- **Drop the masked-ID row.** Rejected: every masked row was allowed, so the row holds.
- **Measure a 16 KiB guest granule.** Not done: the definition's page-size row is one size, and 4 KiB is the size that spikes 1 and 3 run under.

## Open questions

- Does the host's 16 KiB page size show through to the guest in any way the probe did not test (for example, in memory the guest maps at a granule other than 4 KiB)?
- Does a claimed feature trap or fault when a program uses it, and how would the guest see that?
