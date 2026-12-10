---
number: 0006
title: "Spike 3: the machine definition on Hypervisor.framework: 4 KiB guest pages on a 16 KiB stage 2, and masked ID registers with SME masked and SVE not claimed, checked from inside the guest"
type: decision
status: Approved
date: 2026-12-09
amends: []
needs: [0001, 0003, 0005]
---
# ADR 0006: Spike 3: the machine definition on Hypervisor.framework: 4 KiB guest pages on a 16 KiB stage 2, and masked ID registers with SME masked and SVE not claimed, checked from inside the guest

Approved by the owner on 2026-12-10, once its open questions were closed. Proposed on 2026-12-09. A second sitting on 2026-12-10 measured its open questions: the guest's and the hypervisor's page granules, SME in the guest, and the memory of a run shorter than the process-tree footprint's sample. The owner chose the stage-2 granule and what the definition presents for SVE and SME on 2026-12-10 (decisions 1 and 2).

## Context

[ADR 0001](0001-belljar-product.md) makes spike 3 step 3: on Hypervisor.framework, a guest with 4 KiB pages and masked ID registers, checked from inside. Its result is which rows of the machine definition the hypervisor allows, and the definition drops a row it does not allow. The rows that spike 3 tests are "Page size" (one size, 4 KiB) and "CPU features" (masked ID registers) in the definition's table.

Spike 1 ([ADR 0003](0003-spike-1-is-a-go.md)) already runs its guest with a 4 KiB granule, so the page-size row is partly shown. Masking was not tested.

Two granules are involved. The **guest's granule** is the page size of the tables the sentry builds, which a program sees. The **stage-2 granule** is how Hypervisor.framework backs guest-physical memory with the host's; the host's own page size is 16 KiB. macOS 26 added `hv_vm_config_set_ipa_granule`, which sets the stage 2 to 4 KiB or 16 KiB.

## Decision

1. **Page size: the guest uses 4 KiB pages, on the hypervisor's default stage 2 of 16 KiB** (the owner, 2026-12-10). Every mapping of host memory into a guest is aligned to 16 KiB, in address and in size.
2. **CPU features: a feature is masked by a clear, as the probe did** (four ISAR0 fields, SVE in PFR0, SME in PFR1). **SME is masked and SVE is not claimed, in every mode** (the owner, 2026-12-10): ID_AA64PFR1_EL1's SME field reads 0, and SME access stays off in CPACR_EL1, so an SME instruction traps to the sentry, which delivers SIGILL. A later ADR may present SME; it would need the sentry to save SME state when it switches threads and in signal frames.
3. **No row is dropped.** Every row the definition names for this spike is allowed.

The specs are in `measurements/belljar/spike-3/` of the organisation repository, and the runs are in belljar's ledgerbook workspace. On an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1. Every run of every cell passed, and each run is its own VM.

### The ID registers

The guest reads its six ID registers through the sentry, at EL1. The host sets each row's masks on the vCPU before the first instruction. Ledgerbook `belljar-spike-3-idregs`, batch `20261209T222546-c0bd`, and again with the `sme` row in batch `20261210T000431-4f7e`, three runs a row:

| Row | Mask on the host | Set status | What the guest reads | Allowed |
|---|---|---|---|---|
| `baseline` | none | none | the host's values | yes (no mask) |
| `atomics` | ID_AA64ISAR0 LSE cleared | 0 | the masked value | yes |
| `crc32` | ID_AA64ISAR0 CRC32 cleared | 0 | the masked value | yes |
| `aes` | ID_AA64ISAR0 AES cleared | 0 | the masked value | yes |
| `sha2` | ID_AA64ISAR0 SHA2 cleared | 0 | the masked value | yes |
| `sve` | ID_AA64PFR0 SVE cleared | 0 | unchanged: the host has no SVE | yes, a no-op here |
| `sve-claim` | ID_AA64PFR0 SVE set to 1 | 0 | SVE set to 1 | yes |
| `sme` | ID_AA64PFR1 SME cleared | 0 | SME 0 (the host's is 0x2) | yes |

The hypervisor accepted every set, and the guest read back exactly the value it was given. It also accepts a feature the host lacks: SVE was claimed and the guest read it.

### SVE and SME

- **The host has SME2 and no SVE.** ID_AA64PFR1_EL1's SME field is 0x2 (FEAT_SME2), and ID_AA64PFR0_EL1's SVE field is 0. The longest streaming vector is 64 bytes. CPACR_EL1 is in force: the value set is the value read back (`belljar-spike-3-sme`, batch `20261209T224557-a1f8`).
- **A claimed SVE does not run.** One `RDVL`, with the SVE claim on or off and SVE and SME access on or off, faulted in every run with exception class 0x1d, the SME access trap (`belljar-spike-3-sve`, batch `20261209T223855-066e`, four cells). An undefined instruction under the same settings faulted with class 0x00, so the fault path reports classes correctly (`belljar-spike-3-control`, batch `20261209T223855-67bd`).
- **SVE instructions run only in streaming mode.** A plain SME instruction (`RDSVL`), and `RDVL` between `SMSTART` and `SMSTOP`, fault with SME access off and run with it on (`belljar-spike-3-sme-insn`, batch `20261209T224557-a864`; `belljar-spike-3-sme-stream`, batch `20261209T224557-b67c`). So the trap is not an EL2 setting that CPACR_EL1 cannot clear: it is an SVE instruction outside streaming mode, on a host without SVE. That explains the data; the Arm rule for this case was not checked against the architecture text.
- **Streaming state survives the host.** The guest entered streaming mode, filled Z0, made 1,000 calls the host answers (each leaves the guest), then found streaming mode still on and Z0 unchanged, in 3 runs of 3; with SME access off it faulted at `SMSTART` (`belljar-spike-3-keep`, batch `20261209T235511-3767`). Hypervisor.framework keeps the vCPU's SME state across exits; the sentry's own thread switches and signals would still have to save it.

### Page sizes

- **The guest is offered 4 KiB and 16 KiB granules,** not 64 KiB: TGran4 0, TGran16 1, TGran64 15 in ID_AA64MMFR0_EL1. The host's page size is 16 KiB (`belljar-spike-3-pagesize`, batch `20261209T223933-feaa`).
- **A guest runs with either granule.** The exit-only guest ran with 4 KiB and with 16 KiB tables, under each stage 2, with no difference in start or memory (`belljar-spike-3-granule-start`, batch `20261209T235511-6a85`, 10 runs a cell). Medians were 7.4 to 8.7 ms with overlapping spreads, and the exact peak footprint 2.04 to 2.13 MiB.
- **A 4 KiB mapping needs a 4 KiB stage 2.** One 4 KiB page, at a 4 KiB boundary that is not a 16 KiB one, both in the host's address and in the guest's, holding a value the guest reads and writes back (`belljar-spike-3-pages`, batch `20261209T235510-39d7`, 3 runs a cell):

| Stage 2 | `hv_vm_map` of the page | What the guest saw | With 4 KiB or 16 KiB guest tables |
|---|---|---|---|
| default (16 KiB) | refused: `HV_BAD_ARGUMENT` | a stage-2 abort (class 0x24) | the same |
| `HV_IPA_GRANULE_16KB` | refused: `HV_BAD_ARGUMENT` | a stage-2 abort (class 0x24) | the same |
| `HV_IPA_GRANULE_4KB` | accepted | the host's value; the host read the guest's write | the same |

- **A 4 KiB stage 2 trades time for memory.** The guest wrote one byte every 4 KiB (as a program filling memory) or every 16 KiB over 64 MiB of new memory (`belljar-spike-3-touch`, batch `20261209T235749-45e2`, 10 runs a cell). Footprint is the exact peak footprint.

| Stage 2 | Write every | Time per 16 KiB of memory | Footprint |
|---|---|---|---|
| default (16 KiB) | 4 KiB | 1,304 ns (1,254–1,356) | 66.1 MiB |
| default (16 KiB) | 16 KiB | 1,302 ns (1,249–1,408) | 66.1 MiB |
| 4 KiB | 4 KiB | 4,457 ns (4,371–4,580) | 66.2 MiB |
| 4 KiB | 16 KiB | 1,324 ns (1,277–1,403) | 18.2 MiB |

  With a 4 KiB stage 2, macOS charges each 4 KiB page the guest touches. Memory touched sparsely costs up to four times less, and memory filled densely takes four faults per 16 KiB: 3.4 times the time, about 292 ms per GiB against 85 ms. An explicit 16 KiB stage 2 measured the same as the default.

### Start and memory against gvx and the microVM

**Spike 1 with the tree figure** (`belljar-spike-1-start`, batch `20261209T222238-6d02`, ten runs a cell). The process-VM took 114.1 ms (113.7–115.0) with a tree of 2.08 MiB. The microVM took 243.7 ms (219.0–271.3) with a tree of 126.8 MiB (124.8–129.9). Spike 1's guest makes 1,100,000 system calls, so its start time is not compared with gvx's `true`.

**A world that runs nothing** (`belljar-start-compare`, batch `20261209T222820-8ae9`, ten runs a cell, interleaved, after a warm-up). Spike 3's exit-only guest does the same work as the others: a world is made, one program exits, and the world is torn down.

| Cell | Wall time, median (range) | Memory |
|---|---|---|
| spike 3, exit-only guest | 9.5 ms (9.1–10.0) | exact peak footprint 2.06 MiB (2.06–2.06) ¹ |
| gvx, `true` in alpine:3.20 | 21.4 ms (20.4–23.6) | process-tree footprint 15.6 MiB (15.3–18.1), a lower bound |
| ampoule microVM, `true` | 237.5 ms (216.4–255.0) | process-tree footprint 126.7 MiB (125.5–129.4), a lower bound |

¹ The tree is sampled every 5 ms, and a run of about 9 ms gave it too few samples (it read 0.08 MiB). The process instead prints its own `ri_lifetime_max_phys_footprint`, which the kernel keeps exactly (`belljar-spike-3-granule-start`, the 4 KiB guest on the default stage 2).

The spike's start is the fastest of the three, and its spreads do not overlap with either other. Its exact peak footprint is below gvx's lower bound by a factor of more than seven, so it holds less memory than gvx, whatever gvx's true peak.

## Consequences

- Step 3 is done as a spike. The definition's table gains the masks above as its CPU-features rows, with SME masked and no SVE claimed, and its page-size row is 4 KiB on a 16 KiB stage 2.
- **The platform adapter for Hypervisor.framework creates its VMs with the default stage 2,** so it needs no macOS 26 API. Every guest-physical range it maps, including images and memory snapshots mapped from files ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md)), is aligned to 16 KiB. That matches ADR 0004's 16 KiB extents and the sentry's allocator, which fills whole 16 KiB pages.
- **A world whose memory is sparse pays whole 16 KiB pages.** The sentry's allocator keeps memory dense, which is where the default stage 2 is fastest.
- **The sentry answers an SME instruction with SIGILL,** as Linux does on a machine without SME. A program that tests the feature sees none, and uses its other code.
- **Memory of a run shorter than a few 5 ms samples is read by its exact peak footprint,** as spike 3 does. belljar's own probes and its start report it. Whether sequester records it for every command is sequester's decision, and belljar does not need it.
- Step 4, static programs over an image, is next, as [ADR 0001](0001-belljar-product.md) orders the steps.

## Alternatives considered

- **A 4 KiB stage 2** (`HV_IPA_GRANULE_4KB`). Rejected by the owner: memory filled densely takes 3.4 times as long, against the dense allocator of ADR 0004, and it needs macOS 26. What it gives, sparse memory charged per 4 KiB and files mapped at 4 KiB boundaries, does not outweigh that.
- **A stage 2 chosen per world.** Rejected: two paths to build and test, for a gain only sparse worlds see.
- **16 KiB guest pages.** It runs, and costs the same at start. Rejected: Linux programs are built and tested for 4 KiB pages, and 4 KiB is the size every supported host can give a guest.
- **Present SME when the host has it, in the non-deterministic mode.** Rejected for now by the owner: Hypervisor.framework keeps the state across exits, but the sentry would need to save it on its own thread switches and in signal frames, and worlds would differ between Macs. A later ADR may add it.
- **Claim SVE, so that programs that test for it run.** Rejected: a claimed SVE instruction faults on this host.
- **Drop the masked-ID row.** Rejected: every masked row was allowed, so the row holds.

## Open questions

None.
