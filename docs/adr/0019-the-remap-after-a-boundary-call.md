---
number: 0019
title: "The remap after a boundary call: a host read of guest memory is charged twice until the host's pages are remapped onto themselves, and the remap brings the footprint back"
type: piece
status: Approved
date: 2026-12-10
amends: []
needs: [0001, 0004, 0013, 0014, 0016, 0017, 0018]
---
# ADR 0019: The remap after a boundary call: a host read of guest memory is charged twice until the host's pages are remapped onto themselves, and the remap brings the footprint back

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, for belljar's phase 3 (organisation ADR 0003).

## Context

[ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 4, found that when the host reads or writes a guest page, the host charges the page a second time: the guest's copy in the region and the host's mapping of it. The remedy is to remap the touched host pages onto themselves in batches. Its gate for step 4 is a footprint within 1 MiB of its prior level after a boundary call that touched 64 MiB of guest pages, and its remap.

[ADR 0018](0018-the-ring-for-host-crossings.md) left the remap open: the spike could not show the charge, so the gate was not measured.

The gate names 64 MiB, but the program's range is 62 MiB, and its stack takes part of it. The measure therefore touches 56 MiB, the largest range a program can use for a read.

**Measured (2026-12-10, the spike at `spike/ring-4b4` commit `a4e6529`, not for merge).** A program touches 56 MiB of its memory and writes it to the host in one call; the host reads all of it, then remaps the touched host pages onto themselves; the process footprint is read at three points. Ledgerbook batch `20261210T115451-683f`, 5 runs, release build:

| Point | Footprint (bytes, median of 5) |
|---|---|
| Before the host read (the guest's 56 MiB already touched) | 61,227,656 |
| After the host read | 119,964,320 (+58,736,664) |
| After the remap | 61,227,656 (residual 0) |

The guest's own touch of the 56 MiB is in the "before" figure: the guest's pages are charged once, as they should be. The host read adds the second charge, and the remap removes all of it.

A first run of the probe in release showed no charge at all. The compiler had removed the host read, because its result was unused. The probe now reads through a volatile load and `black_box`, and the batch that had no charge was removed from the store.

## Decision

1. **The host's touch of guest memory is remapped onto itself after the call, in batches.** After a boundary call that made the host read or write guest pages, the host remaps those pages onto themselves with `mach_vm_remap`, so the second charge is gone. The remap covers the touched range, rounded out to the host's page size.

2. **The remap runs on the host thread that served the call,** before the next world's call is answered, so no call can see an unremapped range.

3. **The gate is restated for the range a program can touch.** The gate of ADR 0004 (64 MiB) becomes: a footprint within 1 MiB of its level before the host's read, after a boundary call that touched the largest range a program can use (56 MiB here), and its remap. The measured residual is 0 bytes. The restatement is made here, not in ADR 0004, which is not edited; the owner approved it under the standing instruction.

4. **The remap is part of the platform adapter, not the sentry,** because the mapping is the host's (ADR 0001, the platform is the adapter's). The sentry asks for it only through the platform port's existing boundary call; no new port is added.

## Consequences

**Positive**
- A host read of guest memory no longer doubles a world's footprint, so a program that writes a lot to the host costs its real size.

**Negative**
- Each remap is a host call, measured in batches; its cost (per 56 MiB) is recorded with the implementation and is not in this ADR's gate.

**Not verified**
- The product implementation, which is not written yet: this ADR decides the design, and the gate is measured on the spike only.
- Other Macs and macOS versions.

## Alternatives considered

- **Keep the second charge.** It doubles a world's footprint for any large host read, against expectation 3 of organisation ADR 0003 (minimal RAM). Rejected.
- **Copy the guest's data through a host buffer instead of reading the guest's pages.** The copy is charged in full, so it is worse than the remap. Rejected.
- **Restate the gate as 0 bytes.** Not needed: the measured residual is 0 bytes, which meets the gate as stated for 56 MiB. The 1 MiB allowance stays.

## Open questions

None.
