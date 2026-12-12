---
number: 0072
title: "inotify, from the world's own changes"
type: piece
status: Approved
date: 2026-12-12
amends: []
needs: [0023, 0033, 0040, 0061, 0064, 0068]
---
# ADR 0072: inotify, from the world's own changes

Approved by the owner's standing instruction of 2026-12-12 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

A harness's tools watch files: Node's `fs.watch` (and chokidar, vite and `tsc --watch` above it), `cargo watch`, test runners in watch mode. On Linux they use `inotify_init1` (call 26), `inotify_add_watch` (27) and `inotify_rm_watch` (28). In a world, call 26 ends the run as an unknown call ([ADR 0061](0061-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md), decision 9).

Facts, read from the code and checked on 2026-12-12, as in [ADR 0070](0070-a-worlds-program-counters-sampled-for-a-profile.md):

- Every change a world makes goes through its layer ([ADR 0023](0023-step-4c-a-world-writes-a-layer-and-spills.md)): `openat` with `O_CREAT` or `O_TRUNC`, `write`, `pwrite64`, `ftruncate`, `mkdirat`, `unlinkat`, `renameat2`, `symlinkat`, `fchmod`, `fchmodat`, `utimensat`. A world without a layer changes nothing. Nothing outside the world changes its files while it runs: a refresh from the host is phase 4's.
- carboy gives each entry a number, the image's or a new one beyond the image's, and keeps it when the entry is renamed, with everything under a renamed folder. A number names an entry as Linux's inode does.
- Linux reads events as whole records: `wd`, `mask`, `cookie`, `len`, then the name padded with zeroes to a multiple of 16. A buffer too small for the next record is `EINVAL`. An event equal to the last one not yet read is merged with it. When the queue is full, one `IN_Q_OVERFLOW` (wd -1) is queued and later events are lost. libuv reads an instance made with `IN_NONBLOCK` when epoll says it is readable.
- Linux's defaults: 128 instances and 8,192 watches for a user (`EMFILE` and `ENOSPC` past them), 16,384 queued events.
- The sentry's 2 MiB block has about 68 KiB left under the control block ([ADR 0064](0064-64-processes-and-a-table-of-them-apart-from-the-sentry.md)). The sentry's area has free blocks after the spaces' records, which only EL1 reaches.

## Decision

1. **The three calls are answered.** `inotify_init1` takes `IN_NONBLOCK` and `IN_CLOEXEC` and gives a description (`Slot::Inotify`), shared by duplicates and by `fork` as every description is ([ADR 0033](0033-descriptions-pipes-and-duplicates.md), [ADR 0068](0068-1024-descriptions-in-the-table-apart-from-the-sentry.md)), and closed with its last name.
2. **A watch names an entry by its number,** as Linux names an inode. `inotify_add_watch` resolves the path from the working folder, through the layer when there is one, following a symlink unless `IN_DONT_FOLLOW`; `IN_ONLYDIR` refuses a file with `ENOTDIR`. The same entry watched again by an instance gives the same `wd`, its mask replaced, or added to with `IN_MASK_ADD`; `IN_MASK_CREATE` refuses it with `EEXIST`. A mask with no event bit is `EINVAL`. `wd`s count up from 1 in each instance. `IN_ONESHOT` ends a watch after its first event.
3. **Events come from the world's own changes,** to a watch on the folder that holds the entry (with the entry's name) and to a watch on the entry itself (with none), with `IN_ISDIR` for a folder:

   | Change | The folder's watch | The entry's watch |
   |---|---|---|
   | A file, folder or symlink made (`openat` with `O_CREAT`, `mkdirat`, `symlinkat`) | `IN_CREATE` | |
   | A write, a truncation (`write`, `pwrite64`, `ftruncate`, `openat` with `O_TRUNC`) | `IN_MODIFY` | `IN_MODIFY` |
   | A mode or a time set (`fchmod`, `fchmodat`, `utimensat`) | `IN_ATTRIB` | `IN_ATTRIB` |
   | The last close of a description opened to write | `IN_CLOSE_WRITE` | `IN_CLOSE_WRITE` |
   | A removal (`unlinkat`) | `IN_DELETE` | `IN_DELETE_SELF`, then `IN_IGNORED`, and the watch ends |
   | A rename (`renameat2`) | `IN_MOVED_FROM` on the old folder, `IN_MOVED_TO` on the new, one cookie | `IN_MOVE_SELF`; an entry it replaced gets `IN_DELETE_SELF` and `IN_IGNORED` |
   | `inotify_rm_watch` | | `IN_IGNORED`, and the watch ends |

   **Not made:** `IN_ACCESS`, `IN_OPEN` and `IN_CLOSE_NOWRITE` (a read makes no event), `IN_ATTRIB` for `fchown` (it changes nothing in a world, [ADR 0043](0043-the-small-calls-of-a-build-proc-self-exe-getrusage-linkat-fchown.md)), and `IN_UNMOUNT`. A watch may ask for them and gets none. A file removed while it is open gets `IN_DELETE_SELF` at the removal, where Linux waits for its last close.
4. **Limits:** 32 instances in a world (`EMFILE` past them), 8,192 watches (`ENOSPC`), and 32 KiB of events for each instance; past that, one `IN_Q_OVERFLOW`, as Linux does at its own limit. An event equal to the last one not yet read is merged with it.
5. **The watches and the queues are in a block of the sentry's area,** after the spaces' records, backed at the first `inotify_init1` (`Memory::watch_area`, 1,179,648 bytes). A world that never watches backs nothing, and a change in it tests one counter. The instances' small state (their queues' lengths, the next `wd`) is in the sentry, so `poll` and epoll read it without the block. A change looks at the watches only when a 1,024-bit filter of the watched numbers holds its folder's or its entry's.
6. **Reading:** whole records into the buffer, `EINVAL` when the first does not fit; an empty queue is `EAGAIN` for an instance with `IN_NONBLOCK`, and otherwise waits on the poll word ([ADR 0040](0040-a-poll-that-waits-for-a-pipe.md)). `poll` and epoll see an instance readable while it holds an event; `FIONREAD` gives the bytes queued.

### Results

Measured with ledgerbook on 2026-12-12, on the Apple M5 Pro, release commands, interleaved, 10 runs each, load average about 4 to 5 (the organisation's `measurements/belljar/step-6r`; the before is ADR 0071's commit `dd0a0eb`). Ticks of 24 MHz:

| Measure | Before | This change | Batch |
|---|---|---|---|
| 100,000 one-byte `pwrite64`s in a layer, no watch | 329,669 (315,016 to 433,955) | 341,229 (323,712 to 478,152), within the noise | `20261212T002639-cb60` |
| The same writes, then with their folder watched for `IN_MODIFY` | 328,884 (320,618 to 375,164) | 449,426 (442,296 to 540,739): about 50 ns more a write, the spreads apart | `20261212T002705-271b` |
| `open_close_in_folder`, `read_and_seek`, `fstat` (100,000 each) | 265,123; 161,775; 91,467 | 263,379; 164,786; 93,370, each within the noise | `20261212T002707-08b0` |
| `null_call`, four sittings | medians 71,046; 74,240; 74,354; 73,784 | 76,406; 89,476; 74,916; 78,597, each within the noise | `20261212T002707-08b0`, `20261212T003338-e913`, `20261212T003414-1aa9`, `20261212T003420-b3d5` |

- **A world that never watches pays nothing measurable** for a write, an open, a read or a stat.
- **A null call's fastest run is 1.9% to 6.8% slower in each of the four sittings,** though every spread overlaps: under 1 ns a call, if it is real. It was not chased. The code of a null call is unchanged; the sentry's state grew by about 660 bytes, and [ADR 0071](0071-the-sentrys-stacks-start-off-a-16-kib-boundary.md) showed a cost that follows where things lie.
- **A watched write costs about 50 ns more:** the filter holds its folder's number, so the watches are scanned and the event merged with the last one not yet read. A watch on another folder costs a write only the filter's test.

### Tests

- `belljar-linux`, `tests/inotify.rs`, against a real carboy image and layer: the flags and the limit of instances; a memory with no area; a file made, written and closed in a watched folder; whole records, `EINVAL` for a small buffer, and a blocking read that waits; a watched file's own changes and its removal ending the watch; a rename's two events with one cookie, and a watch that follows the entry; a folder's `IN_ISDIR`; the checks of `inotify_add_watch`; `inotify_rm_watch` and `IN_ONESHOT`; one `IN_Q_OVERFLOW` for a full queue; epoll seeing an instance readable; a closed instance leaving no watch; 8,192 watches and `ENOSPC`; and random changes under random watches, every read giving whole records with a `wd` an instance gave and a cookie only on a rename.
- `tests/properties.rs`: the three calls among the random calls, with random arguments.
- `belljar-hvf`, `tests/inotify.rs`, on the hypervisor: a blocking `read` of an instance ends with another thread's changes, in order, the rename's two with one cookie; writes with their folder watched merge into one event.
- `tests/node.rs` (opt-in): `fs.watch` of a folder in Node sees a file made and written in it (`rename a`, then `change a`).

Not verified: Linux's and Windows' behaviour on their own machines (crosscheck runs the logic's tests on Linux and under Wine); chokidar, vite and `cargo watch` themselves, beyond Node's `fs.watch`; whether the null call's shift is real.

## Consequences

- Node's `fs.watch`, and the watchers built on inotify, run in a world and hear its changes as they are made, with no polling.
- A world that watches backs one more 2 MiB block of the sentry's area, of which the watches and queues take 1.13 MiB; one that never watches backs nothing.
- **What differs from Linux:** no event for a read, an open or a close with no write, and none for `fchown`; `IN_DELETE_SELF` comes at the removal of a file still open, not at its last close; 32 instances, not 128.
- **The host's changes make no event** until a refresh exists (phase 4).
- **Breaking:** `Memory` has a new method, `watch_area`, with a default that has no area.

## Alternatives considered

- **Watch paths, not numbers.** A watch would not follow a rename, and a folder renamed would lose the watches under it. Rejected.
- **The watches in the sentry's block.** 8,192 watches and 32 queues do not fit in the 68 KiB left. Rejected.
- **Answer `inotify_init1` with `ENOSYS`.** libuv then fails `fs.watch`, and chokidar falls back to polling every file with `stat`. Rejected: the harness's watchers would see changes late, at a cost for each file.
- **Events from the host's changes too.** No refresh exists yet; it is phase 4's, and its events come with it. Rejected for now.
