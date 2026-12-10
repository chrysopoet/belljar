---
number: 0024
title: "Paths are filled in place, never moved, and a read looks its file up once: a read through a layer that holds a change costs under twice a sealed one"
type: piece
status: Approved
date: 2026-12-10
amends: [0023]
needs: [0004, 0023]
---
# ADR 0024: Paths are filled in place, never moved, and a read looks its file up once: a read through a layer that holds a change costs under twice a sealed one

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0023](0023-step-4c-a-world-writes-a-layer-and-spills.md) measured the whole read of `ws-100000` at 16.2 ms sealed and 199.7 ms through a layer that holds one change, and named carboy's merged view as the cause. That cause was a guess, and it is wrong.

Measured on this machine with ledgerbook, measurement `belljar-step-4d-walk-parts`, batch `20261210T170153-2ae0` (5 runs a cell, 24 MHz ticks, median):

| Part of the walk | Sealed | Through a layer with a change | Per file, added |
|---|---|---|---|
| The folders only | 47,077 | 122,222 | (per folder) |
| Open and close only | 248,154 | 2,489,091 | 0.93 us |
| One read a file | 317,057 | 3,645,935 | 0.48 us more |
| Whole | 391,206 | 4,791,489 | 1.83 us |

A sample of the host's cost test (`per_call_cost_with_a_layer`, macOS `sample`) shows where the time goes: about two thirds of it is `memmove`, called from `resolve_path` and `PathBuf::raw`. carboy's lookups (`find_row`, `Image::find_parts`, the hash) are about a sixth. A path is a 4 KiB buffer, `PathBuf`, and the code returns it by value: from `raw_path`, `slot_path`, `base_path` and `node`, inside `Found`, and in the splice of a symlink. Each return moves all 4 KiB, several times a call. In the guest the sentry is built without SIMD (ADR 0009), so each move costs more there.

## Decision

1. **A path buffer is filled where its caller keeps it, and never moved.** Every function that makes a path takes `&mut PathBuf` and writes into it: a descriptor's path, the folder `dirfd` names, an image entry's path (now the entry's own path, one copy), and the path a resolution finds, which starts as the folder it resolves from. `Found` no longer holds a path. Only the bytes of a path are copied, never the whole buffer. The program's path is read in place, not copied.
2. **A symlink is spliced in place:** what follows the link moves up by the target's length, and the target is written before it.
3. **A read through a layer looks its file up once.** When the program's whole buffer is in its memory, as it nearly always is, the read goes straight to carboy's `read_at`. Only a buffer that runs past the program's memory asks the file's size first, so a read that the file's remaining bytes fit in is answered and not refused with `EFAULT`, as on Linux.
4. **The criterion, as built:** the whole read of `ws-100000` through a layer that holds a change has a median under twice the sealed read. The draft of this ADR asked for at most 20 ms, the sealed read's gate, which is within 25% of sealed. The build does not reach it (below). What is left is carboy's merged lookup: each name is looked up by hashing its whole path twice, once in the layer and once in the image, where the sealed read hashes only the name, from the folder's saved hash state. Closing the gap needs carboy to look up one name in a folder through the layer from a cursor, which is a change of carboy's interface. It is deferred, by the rule to optimise only what a measurement shows is slow: the read is 72 times faster than the host's (2,106 ms, [ADR 0009](0009-step-4a-the-walk-meets-its-gate.md)), and the phase's gate is a build against the host. A build's measurement decides whether it is needed.

### Results

Measured with ledgerbook, measurement `belljar-step-4d-walk-parts` (5 runs a cell, 24 MHz ticks, median; spec in the organisation's `measurements/belljar/step-4d/`):

| Part of the walk | Sealed | Through a layer with a change, before | After decisions 1 and 2 | After decision 3 too |
|---|---|---|---|---|
| Batch | | `20261210T170153-2ae0` | `20261210T170641-042e` | `20261210T170851-cefa` |
| The folders only | 47,466 | 122,222 | 75,625 | 74,705 |
| Open and close only | 251,910 | 2,489,091 | 345,226 | 342,868 |
| One read a file | 314,828 | 3,645,935 | 586,775 | 521,446 |
| Whole | 392,442 (16.4 ms) | 4,791,489 (199.6 ms) | 840,336 (35.0 ms) | **698,329 (29.1 ms), 1.78 times sealed** |

The sealed cells did not move (spread within 2% across the three batches). On the host, the cost test `per_call_cost_with_a_layer` went from 205 ns a call after a change to 76 ns after decisions 1 and 2.

**The criterion is met:** 698,329 ticks is under twice sealed (784,884).

Tests: the layer tests and the random calls of [ADR 0023](0023-step-4c-a-world-writes-a-layer-and-spills.md) pass unchanged, through relative and absolute symlinks that exercise the splice; `a_read_past_the_programs_memory_gives_the_bytes_the_file_has` checks decision 3's fallback, at the end of the file, and its `EFAULT`.

## Consequences

- ADR 0023's statement of the cause, carboy's merged view looking a path up from the root, is replaced by the measurement above: the cause was belljar's own copies of 4 KiB buffers. carboy's lookup is the smaller part that is left.
- A path can no longer be returned by a function, so new code that makes one takes the caller's buffer, as the comment on `PathBuf` says.
- A read through a layer pays one merged lookup. While nothing is written after a file is opened, its bytes could be read without any lookup. That needs carboy to say, at the open, that the path's version is the image's. It goes with the cursor, to the deferred ADR.
- The speed has no test of its own, since a test may not rely on timing; the spec `walk-parts.toml` measures it again.
- **Not verified:** Linux and Windows behaviour (the hypervisor adapter is macOS only; crosscheck runs the `belljar-linux` tests on Linux and under Wine).

## Alternatives considered

- **carboy's lookup of one name in a folder through the layer, from a cursor, now.** It is the rest of the gap, and a change of carboy's interface. Deferred until a build shows the opens matter (decision 4).
- **Keeping the path in the layer zone's buffers instead of on the stack.** The stack buffer costs nothing when it is not moved, and the zone's buffers belong to the descriptors. Rejected.
- **A smaller path buffer.** `PATH_MAX` is Linux's, and a program may give a path that long. Rejected.
- **Keeping the 20 ms criterion and not approving.** The rest of the gap is not belljar's code, and closing it would optimise a read that is already far under the host's. Rejected; the deferred ADR carries it.

## Open questions

None. Whether a read must look its file up once was answered by measurement: it saves 142,007 ticks on the whole walk (840,336 to 698,329), and is decision 3.
