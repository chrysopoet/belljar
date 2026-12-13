+++
id = "ppju"
title = "The sentry's stacks start at 16 KiB"
date = 2026-12-12
needs = ["srkc", "auge", "2f5m", "dpzs", "pdjd", "v64m"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "No sentry stack starts on a 16 KiB boundary, and each starts 16-byte aligned inside its own block with the first above the page tables"
check = "test crates/belljar-hvf/src/layout.rs::no_sentry_stack_starts_at_a_16_kib_boundary"
+++
# ADR ppju: The sentry's stacks start at 16 KiB

## Context

Since [ADR dpzs](../3-interfaces/dpzs-1024-descriptions-in-the-table-apart-from-the-sentry.md) and [ADR pdjd](../3-interfaces/pdjd-511-pipes-in-the-table-apart-from-the-sentry.md), an open and a close cost more in a world, but not on the host. ADR pdjd lists ten probes that did not explain it, and [ADR v64m](../6-quality/v64m-a-worlds-program-counters-sampled-for-a-profile.md)'s profile put the added samples in `Sentry::lookup`, `Sentry::openat` and `wake_waiters`. That code is the same before and after.

Checked on 2026-12-12, on the Apple M5 Pro, with ledgerbook (the organisation's `measurements/belljar/step-6q`, debug commands, the sentry always release):

- **The defect is still there.** `open_close_in_folder` (100,000 opens and closes) takes 238,568 ticks before ADR dpzs (`6017c0b`) and 281,667 after, the spreads apart (`20261211T235549-9ffb`).
- **The instructions that grew are stack accesses.** Per instruction, ADR v64m's samples in `Sentry::lookup` (the same 3,740 bytes of code before and after) moved to its loads and stores at `sp`, its epilogue first (41 to 88 samples over three runs each). The profile is a diagnosis, not a measurement: a scratch script read it, and was not kept.
- **Where the sentry's stack starts decides the cost.** A scratch build read the first stack pointer's distance below `0x4020_0000` from the environment. With the stack's top at 0 or 16,384 bytes below the block's end, the open and close take 277,216 and 278,169 ticks; with it 1, 2, 3, 4, 6, 8 or 12 KiB below, 239,169 to 245,799 (`20261211T235814-cb6c`, 5 runs each). In finer steps, 0 and 16 bytes below are slow (280,896 and 278,687), and 64, 128, 256 and 512 bytes below are fast (241,198 to 243,385). **The build before ADR dpzs takes 230,283 to 237,832 at every one of these distances** (`20261211T235914-e552`). So the cost comes when the stack starts at a 16 KiB boundary, Hypervisor.framework's page on Apple silicon ([layout](../../../crates/belljar-hvf/src/layout.rs), `HOST_PAGE`), and only after ADR dpzs.
- **What the stack meets is not found.** It is not among the statics: the table of processes aligned to 16 KiB, and every static moved by 64 bytes and by 1 KiB, cost the same as main. It is not the program's stack: an argument of 1,000 bytes costs the same (`20261212T000650-ef8a`: 292,310 to 295,420 ticks, main 293,544, in one sitting on a busier machine). Which access stalls would need the guest's performance counters, which belljar does not read, and which were not tried.

## Decision

1. **Each of the sentry's stacks starts 1 KiB below its block's end:** `layout::STACK_MARGIN`, which `SENTRY_STACK_TOP` (the first thread's) and `thread_stack_top` (every other thread's, [ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md), [ADR auge](auge-a-program-linked-low-and-the-sentrys-own-area.md)) both subtract. Every distance from 64 bytes to 12 KiB measured as fast; 1 KiB keeps away from both ends, and costs 1 KiB of each 64 KiB stack.
2. **A test keeps it:** no stack top lies on a 16 KiB boundary, each is 16-byte aligned and inside its own block, and the first stays above the page tables ([ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md)).

### Results

Measured with ledgerbook on 2026-12-12, before ADR dpzs (`6017c0b`), main (`941de94`) and this change, interleaved, load average about 3.5:

| Measure | Before | Main | This change | Batch |
|---|---|---|---|---|
| `open_close_in_folder`, 100,000, debug, 10 runs | 233,225 (230,895 to 242,315) | 277,490 (274,645 to 285,562) | 240,900 (237,490 to 253,023), +3.3% on the before | `20261212T000502-6cca` |
| `open_close_folder` | 219,951 | 255,086 | 221,377, within the noise of the before | same |
| `open_close_two_names` | 305,555 | 360,632 | 314,711, +3.0% | same |
| `open_missing`, `null_call`, `fstat` | 131,677; 64,390; 83,817 | 136,158; 66,818; 84,818 | 134,154; 66,402; 85,252, each within the noise of main | same |
| `read_and_seek` | 142,260 | 150,276 | 150,611, as main: +5.9% on the before | same |
| The whole read of `ws-100000`, debug, 20 runs | 503,910 (496,057 to 511,970) | 544,558 (538,296 to 563,110) | 515,355 (509,523 to 523,418), +2.3% | `20261212T000514-c6c6` |
| The same, release | 499,114 | 540,835 | 509,121, +2.0% | `20261212T000535-65ac` |

- **The defect is fixed for the most part:** an open and a close are 13% faster than main, within about 3% of the before, and the walk 5% faster, within about 2%.
- **What is left is ADR dpzs's own cost,** not the stack: a description is reached through the table apart from the sentry, and a read or a seek finds its file's bytes by the entry's number. It is not chased here.
- **The walk's gate (500,000 ticks, [ADR vaev](../3-interfaces/vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)) is still missed,** by the before too on this busy machine; a quiet machine is still needed for it.

### Tests

- `layout.rs`: `no_sentry_stack_starts_at_a_16_kib_boundary` fails with a margin of 0 and passes with this one.
- Every other test of the workspace passes, the hypervisor's among them (threads, processes, signals, forks, which run on the moved stacks).

Not verified: Linux's and Windows' behaviour (the layout is the macOS platform's); which access the stack met; whether another layout of the statics brings the cost back at the new distance.

## Consequences

- An open and a close, and a walk, cost in a world about what they cost before ADR dpzs.
- Each sentry stack holds 63 KiB in place of 64 KiB.
- **A cost that follows the stack's place, and no code, can come back unseen.** The calls' benchmark against the last release is what finds it, as it found this one.
- **Breaking:** none.

## Alternatives considered

- **Move the statics.** The table aligned to 16 KiB, and every static moved by 64 bytes or 1 KiB, did not change the cost. Rejected.
- **Revert ADR gccq's table.** It is what lets a world hold 1,024 descriptions and 63 commands at once; the cost was not in it. Rejected.
- **Find the access first, with the guest's performance counters.** Whether Hypervisor.framework lets a guest count them is not known here, and the move fixes the cost whatever the access is. Kept as a step if the cost comes back.
