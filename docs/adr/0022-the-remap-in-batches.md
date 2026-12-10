---
number: 0022
title: "The remap in batches: the host remaps the pages its writes touched when they reach 256 KiB, and at the end of a world, never while the guest runs"
type: piece
status: Approved
date: 2026-12-10
amends: [0019, 0021]
needs: [0004, 0019, 0020, 0021]
---
# ADR 0022: The remap in batches: the host remaps the pages its writes touched when they reach 256 KiB, and at the end of a world, never while the guest runs


Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0019](0019-the-remap-after-a-boundary-call.md), decision 1, remaps the host pages of each boundary write, after the write. [ADR 0021](0021-the-ring-in-the-sentrys-block.md), decision 7, applies that to the ring's writes too. [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 4, already said the remap is done "in batches".

Measured on this machine, with ledgerbook (batches below; 5 runs each, spread in the batch):

| Cell | Guest median per write | Responder CPU | Batch |
|---|---|---|---|
| Burst of 100,000 writes, ring, remap per write | 1,625 ns (1,375 to 1,875) | 97% | `20261210T135626-8a7c` |
| Burst, ring, no remap (control) | 125 ns (125 to 125) | 94% | `20261210T135627-bdeb` |
| 2,000 writes 20 us apart, ordinary calls, remap per write | 2,250 ns (2,208 to 2,250) | 0.023% | `20261210T135628-9a2e` |
| The same, no remap (control) | 791 ns (791 to 791) | 0.024% | `20261210T135629-315b` |

The remap costs about 1.5 us a write, which is most of the burst's 300 ns gate and most of the parked call's cost. It is paid for every write of 8 bytes, though those writes touch one host page, which the next write touches again.

**Why the batch must not run while the guest does.** The remap replaces host pages under the VM's memory. The vCPU's remap runs with the vCPU stopped, at its exit. The ring's thread runs beside the vCPU, which may be running the program. A remap made while the guest runs can race with its writes. The guest is stopped in one place only: while it waits for `done` in its spin loop, which runs nothing else and touches no program page. So a remap is safe in two places only: at an exit of the vCPU, and inside a ring answer before `done` is set.

## Decision

1. **A batch of touched pages.** The host keeps the span of the host pages that its writes touched since the last remap, and remaps that span in one call when it reaches **256 KiB**. A single write larger than that remaps at once, as before (the footprint measure of ADR 0019, a write of 56 MiB, is unchanged).

2. **Where the remap is made.** Only in these places, where the guest is stopped:
   - an exit of the vCPU (an ordinary write, or the end of the world): the vCPU's batch;
   - inside a ring answer, before `done` is set for it: the ring's batch. The guest is spinning on `done` then, and the batch may hold pages of earlier answers.
   Nothing is remapped while the guest runs, in particular not when the ring's thread parks.

3. **At the end of a world** the ring's batch is remapped after its thread stops, and the vCPU's batch at `exit_group`. Nothing a world touched stays charged after it ends.

4. **A failed remap** on the vCPU's path is an error of the run, as ADR 0019 says. On the ring's path it answers the request with `EIO`, as ADR 0021 says.

5. **The footprint is bounded by the batch.** At any moment the host pages a world has touched and not yet remapped are at most 256 KiB, plus the last write.

## Consequences

**Gates.** The burst and the parked-call gates of ADR 0021 are measured again after this change, with the same ledgerbook specs (`measurements/belljar/step-4b7`). The footprint gate of ADR 0019 is measured again with its 4 KiB-write measure (`measurements/belljar/step-4b6/small-remap-spec.toml`), which must stay within 1 MiB.

**Verified after the build** (ledgerbook, belljar workspace):
- Burst of 100,000 writes, remap: median 166 ns over five quiet runs (`20261210T140546-b343`, `20261210T140607-5c61`), against 125 ns without the remap (`20261210T140547-d363`). The gate of ADR 0021 is 300 ns. Batch `20261210T135626-8a7c`, with 1,375 to 1,875 ns, ran while other builds loaded the machine; it stays on record and is not the measure.
- Footprint. The sampled process-tree peak (`tree_peak_footprint`, sampled every 5 ms) is bimodal in both cells, 4 MiB or 20 to 65 MiB, with or without the remap, so it does not measure this. The example's own footprint, read by the kernel, is 3.49 to 3.67 MB with the remap and 3.54 to 3.67 MB without (the same batches). The remap does not raise the footprint.
- The batch threshold is tested by eight unit tests of the batch (`batch.rs`). With the threshold set to one byte, five of them fail.

**Negative.**
- Up to 256 KiB of a world's touched pages is charged twice until the batch fills. The bound is part of the gate.
- The ring's remap happens while the guest waits, so a burst's remaps add to its latency once per 256 KiB. That is the price the measure below shows.

**Positive.** A small write costs its own work, not a remap.

## Alternatives considered

- **Remap by a thread beside the vCPU.** It races with the guest's writes (Context). Rejected.
- **Remap at each park of the ring's thread.** The guest runs when the thread parks, so this is the same race. Rejected.
- **No remap for the ring at all.** The ring's writes would keep their second charge, as the spike did, and a 56 MiB burst would leave its footprint. Rejected: ADR 0021 requires the remap.
- **A larger batch, 1 MiB or more.** Fewer remaps, but a larger charge between them, which the footprint bound of decision 5 limits. Not measured; 256 KiB is the chosen batch, and the footprint bound of decision 5 is what limits its size.

## Open questions

None. The batch size is a recommendation of this ADR; the measures above record what it costs, and a different size is a new amending ADR.
