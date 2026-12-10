---
number: 0015
title: "An exact reset of a kept region cannot reach 1.2 us: the program may write its whole range, zeroing it costs about 4 ms, and the fresh region stays"
type: piece
status: Approved
date: 2026-12-10
amends: [0014]
needs: [0004, 0010, 0012, 0013, 0014]
---
# ADR 0015: An exact reset of a kept region cannot reach 1.2 us: the program may write its whole range, zeroing it costs about 4 ms, and the fresh region stays

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options.

## Context

[ADR 0014](0014-fresh-region-kept-image-the-discard-does-not-zero.md) left one option for the kept-VM gate of [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 1 (a world's reset at about 1.2 us): an exact reset that zeroes only what the previous world could have written, found from the sentry's watermarks, or a remap. ADR 0014 measured the remap at a world's start of 104 us, and the gate missed by about 90 times.

Before building the watermark reset, this ADR asks two questions with measurements.

**1. What could a world have written?** The program runs at EL0 with its whole range mapped read-write. Its segments, its stack and the arena are all in `PROGRAM` (`crates/belljar-hvf/src/layout.rs`, `0x4020_0000` to the region's end, 64 MiB less 2 MiB). The arena zeroes what it hands out (ADR 0010), but a raw write by the program can land on any page of its range, including pages the arena has not handed out. So the set of pages a world could have written is the whole range, and a watermark (the lowest or highest address the sentry placed) does not bound it. Hypervisor.framework gives no record of which pages a guest wrote.

**2. What does zeroing cost?** Measured with ledgerbook, spec `measurements/belljar/step-4b2/zero-cost.toml`, batch `20261210T110737-aa20` (release, Apple M5 Pro, macOS 27.2, 5 runs, the median of 1000 zeroings of warm memory that is already mapped):

| Size zeroed | Median | Range of the 5 runs |
|---|---|---|
| 4 KiB | 209 ns | 209 ns |
| 16 KiB | 208 ns | 208 ns |
| 256 KiB | 1,042 ns | 958 to 1,125 ns |
| 1 MiB | 3,875 ns | 3,833 to 4,250 ns |
| 2 MiB | 7,625 ns | 7,625 to 8,417 ns |

## Decision

1. **No exact reset of the kept region is built.** The exact set is the whole `PROGRAM` range, 62 MiB. Zeroing it at the measured rate costs about 240 ms a world, many thousand times the gate. The watermark option works only for a range the sentry knows, and the program's range is not one. Recording which pages a world writes, by a fault on each first write, was not measured and is not built: its cost grows with the pages a world touches, and no measurement shows it below the remap's 104 us.

2. **The fresh zeroed region of [ADR 0014](0014-fresh-region-kept-image-the-discard-does-not-zero.md) stays**, with its guarantee, and its test `a_world_leaves_no_memory_for_the_next_one`. ADR 0014's decision 4 is answered: the candidate reset is rejected by this measurement, the remap is kept.

3. **The gate of 1.2 us is recorded as missed,** with its measured floor. A world's start on the kept image is 104 us (ADR 0014, batch `20261210T110319-ca9f`); the remap of the region is most of it. This ADR does not restate the gate.

4. **The next lever is the size of the region,** not the reset. The region's 64 MiB is one `hv_vm_map`, and its map and unmap are a share of the 104 us. A smaller `PROGRAM` range would lower it, at the cost of a memory limit for programs. That is a change to the machine definition and needs the owner's decision: this ADR does not make it. A measurement of the start against the region size is recorded in the next iteration, not here.

## Consequences

**Positive**
- The guarantee and its cost are both measured: no residue, at 104 us a world.
- The rejected reset is recorded with its numbers, so no one builds it by mistake.

**Negative**
- The gate of 1.2 us is missed by about 90 times, and it stays missed.

## Alternatives considered

- **A watermark reset, zeroing the sentry's known ranges.** Rejected: the program may write its whole range, so the known ranges are not a bound.
- **Zeroing the whole range.** Measured above: about 240 ms a world. Rejected.
- **Fault on each first write to find the pages a world touched.** Not measured; not built, as decision 1 says.
- **Shrink the region now.** Not built: it changes the machine definition, which is the owner's decision (decision 4).

## Open questions

None.
