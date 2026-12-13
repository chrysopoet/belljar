+++
id = "hqmp"
title = "127 pipes, buffers backed by blocks"
date = 2026-12-11
needs = ["dpam", "synu", "fr7h", "gnmn", "ta8g"]
amends = ["dpam"]
supersedes = []

[[claims]]
id = "c1"
text = "Pipes in every block of their buffers keep the bytes written to each, read back whole"
check = "test crates/belljar-hvf/tests/pipes.rs::pipes_in_every_block_of_their_buffers_keep_their_bytes"

[[claims]]
id = "c2"
text = "Many commands run at once from Node, each through the shell, and all complete"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_what_a_harness_needs"
+++
# ADR hqmp: 127 pipes, buffers backed by blocks

## Context

[ADR dpam](dpam-descriptions-pipes-and-duplicates.md) gave a world 31 pipes, because 64 descriptors could hold no more. Their buffers of 64 KiB filled one 2 MiB block. [ADR gnmn](gnmn-more-open-files-256-descriptors-and-descriptions.md) raised the descriptors to 256 and left the pipes as they were.

Facts, from Node in a world on 2026-12-11 ([ADR ta8g](ta8g-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md)):

- Node takes three pipes at start, one for each event loop.
- Each child process takes three socket pairs, which is six pipes ([ADR fr7h](fr7h-socket-pairs-as-two-pipes.md)).
- So a harness on Node ran at most four commands at once: with five `child_process.exec` started together, the fifth failed with `ENFILE`.

A harness runs tools in parallel, such as a test runner's workers or a search alongside a build, so four is too few.

## Decision

1. **127 pipes.** 256 descriptors, three of them the standard streams, name at most 126 whole pipes. One more keeps the pipes' bits and the poll word's bit together at 128, one `u128` of waiters to wake. Socket pairs take their two pipes from the same table.
2. **Buffers backed a block at a time.** The buffers lie in four 2 MiB blocks of the sentry's area, 32 pipes to a block (`PIPES_PER_BLOCK`), after the threads' stacks.
   - A block is backed when the first pipe in it is made (`Memory::back_pipe`, which replaces `back_pipes`), and stays backed for the world.
   - A new pipe takes the lowest free index, so a world with 32 pipes or fewer backs one block, as before.
   - The sentry's area has one level-2 table, shared by every address space ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)), so a block backed in one space is the same in all.
3. **The wait words** grow from 48 to 144: one for each pipe, one for each process, and the poll word. They still fit before the tables. A const assertion keeps the pipes' blocks inside the sentry's area and below the physmap.
4. **Processes stay at 16** (`MAX_PROCS`). With 127 pipes, processes are the next limit, at 15 commands at once. Raising them is a step of its own: the process table, the address spaces' records and the bits of `kill`'s targets.

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro, load average 2 to 3. The specs are in the organisation's `measurements/belljar/step-6j`. The before is ADR k3pn (`78965d3`), built in a worktree and run interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| 15 commands at once from Node (`exec`, each through the shell), the whole command: in a world, against `docker run` of the same root, 10 runs each | world 74.5 ms (71.4 to 87.0), Docker 159.4 ms (150.4 to 166.3); before, a world refused the fifth | `20261211T195554-7a2a` |
| The pipe calls, release: 2,000 writes and reads of 4 KiB, then 2,000 round trips waiting in `read` | after 15,741 against before 15,599, then 418,024 against 433,032. Each is within the noise. | `20261211T195552-1eef` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug | after against before: 63,456 / 64,145; 82,894 / 82,954; 142,644 / 145,014; 228,979 / 232,922. Each is within the noise. | `20261211T195525-a6fc` |

- In the same world, 15 commands at once end 0 and a sixteenth is `EAGAIN`, because the 16 processes are taken (checked on 2026-12-11).
- A world's footprint does not change with 32 pipes or fewer, because the first block is the only one backed. A test checks which blocks are backed, so the footprint was not measured again.

### Tests

- `tests/pipes.rs` of `belljar-linux`: 127 pipes and then `ENFILE`. The blocks backed are checked after each pipe: one for the first 32, two from the 33rd, four at the end. 63 socket pairs, then `ENFILE` for the next. The events tests use `PIPES` for their counts.
- `tests/pipes.rs` of `belljar-hvf`: 126 pipes open at once, each filled with 64 KiB of its own pattern and read back whole, through all four blocks, on the hypervisor.
- `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) gains 15 commands at once from Node. Ran on 2026-12-11: passed.

Not verified: Linux's and Windows' behaviour.

## Consequences

- A harness on Node runs up to 15 commands at once; processes are now the limit.
- A world that uses more than 32 pipes holds up to 6 MiB more of pool memory for its buffers, until it ends.
- The sentry keeps 96 more pipe records, each a few dozen bytes.

## Alternatives considered

- **Pipe buffers that grow, a page at a time.** A small pipe would cost less, but each write would have to check for and back pages, and the copy would cross a page edge. A whole block for 32 buffers needs no check after the first pipe. Rejected for now: no world measured needs it.
- **255 pipes, eight blocks.** 256 descriptors cannot name more than 126 whole pipes, so the extra pipes could only be half-open. Rejected.
- **Raise processes in the same step.** It touches other tables and their own tests, and the pipes alone take Node from 4 commands to 15. Kept for its own step.
