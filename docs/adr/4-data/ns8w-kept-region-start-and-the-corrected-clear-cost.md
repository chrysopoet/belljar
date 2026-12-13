+++
id = "ns8w"
title = "The kept-region start with released pages"
date = 2026-12-10
needs = ["zyq4", "jup3", "tz8q", "8mp5", "cgxr"]
amends = ["8mp5", "cgxr"]
supersedes = []

[[claims]]
id = "c1"
text = "A clear zeroes every page that holds bytes and faults in no other page"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_held_pages_and_faults_in_no_other"

[[claims]]
id = "c2"
text = "A clear that fails is reported as a host error, and no panic reaches the caller"
check = "test crates/belljar-hvf/src/mac.rs::a_failed_clear_is_a_host_error_and_not_a_panic"

[[claims]]
id = "c3"
text = "A world leaves no memory behind for the next world on the same platform"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"
+++
# ADR ns8w: The kept-region start with released pages

Approved by the owner on 2026-12-10: the owner chose the released-pages variant, the recommended option, over keeping the pages resident. The resident variant is rejected in Consequences.

## Context

The gate of [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 1, is a world's start of about 1.2 us on a kept VM. [ADR cgxr](cgxr-the-exact-reset-is-zeroing-the-whole-program-range.md) recorded the start at 104 us and rejected an exact reset, because zeroing the 62 MiB program range "costs about 240 ms a world".

That figure is wrong. ADR cgxr's table is in nanoseconds per zeroing, and 62 MiB at 3.9 us a MiB is about 260 us. The owner asked for another try at the gate with the 64 MiB region kept.

### What a world's start is made of

Measured with ledgerbook on one kept platform, the image checked once and the file kept open (batch `20261210T112059-c9d1`, 101 worlds, 5 repeats). The median of each phase:

| Phase | Median |
|---|---|
| Open the image and check its identity (the file kept open) | 0.5 us |
| Parse the program, keep the image, map the region's bytes | 0.2 us |
| Load the program and the tables into the region | 0.7 us |
| Set the vCPU's registers | 0.2 us |
| Run the guest to its end: two VM exits, and the guest's own work | 11.7 us |
| Clear the region after the world (not on the critical path) | 259 us |

The guest counted its own work between the start of the sentry and its exit: 26 to 61 ticks at 24 MHz, so 1.1 to 2.5 us. The rest of the guest's run, about 9 us, is the host's work around its two exits. Spike 1 measured a single boundary `hvc` at 729 ns ([spike 1, ADR x397](../2-design/x397-spike-1-the-sentry-runs.md)).

### The candidates

Each row is the same start (the smallest program, `exit 42`) and the same image, on this Mac, in one spec per cell (ledgerbook, measurement `belljar-step-4b3-start`, 5 recorded runs each).

| Candidate | Critical path, median (range) | Clear off the critical path | Batch |
|---|---|---|---|
| A: a fresh 64 MiB region each world (ADR 8mp5), the image checked once | 76.5 us (75 to 87) | none | `20261210T112058-f7c5` |
| B: the region kept mapped in the VM, cleared after each world | 23.0 us (22 to 25) | 266 us (257 to 311) | `20261210T112058-591a` |
| C: B, and the image file kept open between worlds | 13.2 us (13.1 to 13.7) | 259 us (259 to 266) | `20261210T112059-c9d1` |

The phase breakdown shows the cause of A's cost. A fresh region costs about 10 us to open the image (a path lookup each world), the first touch of each page of the new region, and about 55 us to unmap and free it (`hv_vm_unmap` and `munmap`). B and C keep the region, so they pay neither.

Options rejected by measurement:
- **Skip the clear (B without it).** Not correct: the next world could read what the last wrote. Run only to see whether the clear evicts the sentry's code from cache. It does not: the guest's run is 12 to 23 us either way.
- **Exact reset from the sentry's record.** ADR cgxr rejected it: the program may write its whole range. Clearing the whole range costs the same 259 us as the clear in C.

## Decision

1. **ADR cgxr's figure is corrected.** Clearing the whole 62 MiB program range costs about 260 us a world (batch `20261210T112059-c9d1`, measured directly), not 240 ms. ADR cgxr's title and its decision 1 rest on the wrong figure. ADR cgxr is not edited; this ADR amends it.

2. **The region is kept, and released after the clear.** Candidate C: the region stays mapped in the VM between worlds, and the image file stays open. After each world, whether it ended or failed, a background thread zeroes the whole of the region's program range and then releases its pages to the host (`MADV_FREE_REUSABLE`). Released pages are zero when they are next touched. This amends [ADR 8mp5](8mp5-fresh-region-kept-image-the-discard-does-not-zero.md), which chose a fresh region for each world: the guarantee is the same, and the region is now kept.

3. **No world sees another's memory.** The next world on the platform waits for the clear before it loads anything. A clear that fails is an error the caller sees: the thread's failure is a typed `Host` error with the call `clear`, and the region is unmapped from the VM before the error is returned. A panic in the clearing thread never reaches the caller.

4. **The 1.2 us gate is not met.** The critical path is 71 us with released pages (13 us with resident pages, which is rejected below). The gate is amended by [ADR 7vpb](../6-quality/7vpb-the-start-gate-amended-to-the-kept-region-floor.md), approved by the owner with this choice.

5. **The floor.** A world that runs any program makes at least two VM exits. A boundary `hvc` costs about 0.7 us each round trip (spike 1), and the vCPU's registers are set before every run. So a world's run cannot be much below about 2 us, and 1.2 us would need a world with no run at all.

6. **The code is `crates/belljar-hvf/src/mac.rs`, and the measurement program is `crates/belljar-hvf/examples/start.rs`.** The example is a measurement program kept in the product, with the `--gap-ms` option the spec uses.

## Consequences

Measured with ledgerbook, belljar workspace, release build, ws-100000, the smallest program (`exit 42`), on the final code (the two specs in the org repository's `measurements/belljar/step-4b3-final/`):

| Variant | Start on the critical path, median (min to max) | Back-to-back per world, median (min to max) | Idle footprint |
|---|---|---|---|
| Released pages (as built, decided) | 70.8 us (67.2 to 89.6), batch `20261210T113219-2ca7`, gap 2 ms | 2.15 ms (2.06 to 2.27), batch `20261210T113226-04a7`, gap 0 | 2.4 MB, the same batches |
| Resident pages (rejected) | 13.2 us (13.1 to 13.7), batch `20261210T112059-c9d1` | about 0.26 ms of clear a world | 64 MiB |

The walk stays under its gate: a median of 373,674 ticks, about 15.6 ms (batch `20261210T113238-b307`, 90 runs, the open-path group, against 20 ms).

**Rejected: resident pages.** It starts a world in 13 us, but it holds 64 MiB while the platform is idle. That breaks ADR 4bc4's "an idle world costs nothing" and expectation 3 of ADR x397 of the organisation, minimal RAM, which is a core expectation because local models need it. The owner chose released pages on that basis.

**Positive**
- The clear is measured, not estimated, and it runs off the critical path with the spread recorded.
- Idle memory is 2.4 MB, not 64 MiB.

**Negative**
- Back-to-back worlds cost about 2.15 ms each, against about 76 us for a fresh region with no clear. The cost is paid when worlds start without a gap, such as a swarm of clones (step 7).
- A world's start is 71 us, not the 1.2 us that ADR zyq4 targeted.

## Alternatives considered

- **Keep candidate A (a fresh region each world).** No change; 76 us a world, no clear. Its cost is the image check, the unmap and the first touch of each page.
- **Resident pages (candidate C without release).** See Consequences: rejected for idle memory.
- **A pool of regions prepared ahead.** Not measured: a pool of several multiplies the clear's cost by the pool's size. Could be measured if the owner wants more than one world at a time.
- **Shrink the region.** [ADR cgxr](cgxr-the-exact-reset-is-zeroing-the-whole-program-range.md), decision 4. It lowers the clear in proportion to the region's size, and changes the machine definition, which is the owner's decision.
