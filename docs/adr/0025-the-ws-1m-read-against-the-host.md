---
number: 0025
title: "The read of ws-1m in a world is 431 times faster than the host's: ADR 0004's step-4 criterion of 1.25 times is met"
type: piece
status: Approved
date: 2026-12-10
amends: []
needs: [0004, 0009, 0012]
---
# ADR 0025: The read of ws-1m in a world is 431 times faster than the host's: ADR 0004's step-4 criterion of 1.25 times is met

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) asks, in its row for step 4, that the read of `ws-1m` is within 1.25 times the host's. No ADR has measured it. [ADR 0009](0009-step-4a-the-walk-meets-its-gate.md) met the gate of `ws-100000`, ten times smaller, at 15.5 ms against the host's 2,106 ms.

## Decision

1. **The criterion is met and recorded here.** The read is `read_tree` in a sealed world over a carboy image of `ws-1000000` (1,000,000 files of 64 bytes, 100 to a folder; 1,010,002 entries, 220,073,984 bytes), against carboy's measure example walking the same folder on the host, both warm.
2. **The comparison is a spec kept for each release:** `measurements/belljar/step-4e/ws-1m.toml` in the organisation's repository. Both cells record `total_ms`; the world's cell turns the run's ticks into milliseconds from its frequency.

### Results

ledgerbook, belljar's workspace, measurement `belljar-step-4e-ws-1m`, batch `20261210T171807-f1ef`, 3 runs a cell after a warm-up:

| Cell | Median | Spread |
|---|---|---|
| host | 84,386.6 ms | 84,083.5 to 85,567.9 |
| belljar | 195.9 ms | 195.4 to 198.2 |

`ledgerbook compare`: belljar is better, and the spreads do not overlap. The world's read is 0.0023 times the host's, so 431 times faster. The criterion asked for at most 1.25 times.

The world's run, from the start of the process to its end, took a median of 1,433 ms (`wall_time`): the image's check, about a second for a million entries, is outside the read and is done once for each image a process maps ([ADR 0012](0012-image-check-once-per-image.md)).

## Consequences

- Of ADR 0004's row for step 4, what is still open is what needs step 5: the read of `ws-1m` by a mapping, and a guest's `mmap` of image files.
- **Not verified:** the read on Linux and Windows, where the host's own read would differ. The world's read runs on macOS only.

## Alternatives considered

- **Comparing in ticks against the host's milliseconds by hand.** A comparison is made by ledgerbook, from one observation in both cells. Rejected.

## Open questions

None.
