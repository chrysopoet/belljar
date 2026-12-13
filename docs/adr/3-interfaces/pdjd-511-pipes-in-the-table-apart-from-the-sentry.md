+++
id = "pdjd"
title = "511 pipes in a table of their own"
date = 2026-12-12
needs = ["dpam", "synu", "fr7h", "hqmp", "2f5m", "kvru", "dpzs"]
amends = ["hqmp", "2f5m"]
supersedes = []

[[claims]]
id = "c1"
text = "A world holds 511 pipes at once, and the pipe past them is refused with ENFILE"
check = "test crates/belljar-linux/tests/pipes.rs::pipe2_checks_its_flags_and_its_limits"

[[claims]]
id = "c2"
text = "Waiters on the highest pipes and on the poll word are woken in order"
check = "test crates/belljar-linux/tests/pipes.rs::waiters_on_the_last_pipes_and_on_the_poll_word_are_woken_in_order"

[[claims]]
id = "c3"
text = "A socket pair takes two pipes, so 255 pairs fit, and closing a pair gives both pipes back"
check = "test crates/belljar-linux/tests/pipes.rs::socket_pairs_use_two_pipes_each_and_give_them_back"

[[claims]]
id = "c4"
text = "Pipes in each block of their buffers keep the bytes written to them"
check = "test crates/belljar-hvf/tests/pipes.rs::pipes_in_every_block_of_their_buffers_keep_their_bytes"

[[claims]]
id = "c5"
text = "The sentry's wait words lie in its own block below the tables and outside the program's memory"
check = "test crates/belljar-hvf/src/layout.rs::the_wait_words_lie_in_free_words_of_the_sentrys_block"
+++
# ADR pdjd: 511 pipes in a table of their own

## Context

[ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md) left pipes as a world's limit: Node runs 20 commands at once, and the 21st is `ENFILE`, as each command through `exec` takes six of the 127 pipes. [ADR dpzs](dpzs-1024-descriptions-in-the-table-apart-from-the-sentry.md) gave a world 1,024 descriptions, so pipes alone stood in the way.

Facts, read from the code on 2026-12-12:

- A pipe's record (`Pipe`) is 24 bytes, and the 127 records were part of the `Sentry` value; 511 would add 9 KiB to it, which the sentry builds on its 64 KiB stack at each world's start ([ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md), decision 3).
- The pipes to wake were the bits of a `u128`, with bit `PIPES` for the poll word ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)), so 127 was the most a `u128` could hold.
- A slot names a pipe by a `u8`, and a socket's two pipes by two ([ADR fr7h](fr7h-socket-pairs-as-two-pipes.md)).
- The wait words lie from `0x4010_6000` to the tables at `0x4010_8000`: 2,048 words, of which the pipes, the processes, the lock word and the poll word took 193.
- The pipes' buffers are blocks of the sentry's area after the threads' stacks, 32 pipes a 2 MiB block, backed at the first pipe of each ([ADR hqmp](hqmp-127-pipes-backed-a-block-at-a-time.md)); the area's level 2 table has 512 entries.
- A pipe takes two descriptions. 1,024 descriptions, three of them the streams, hold at most 510 whole pipes.

## Decision

1. **511 pipes** (`PIPES`): as many whole pipes as the world's descriptions hold, and one more, so the pipes' bits and the poll word's are 512. A pipe with only one end open takes one description, so 511 can be open at once.
2. **The bits to wake are a set of eight `u64`.** Bit `PIPES` is the poll word, as before; the lowest bit set is woken first.
3. **The pipes' records are in the table apart from the sentry,** `Processes`; a record of zeroes is a free pipe. What every call may look at, the bits to wake, the poll word and each thread's progress through a write, stays in the sentry, as the locks keep their count there ([ADR kvru](../5-control/kvru-locks-that-keep-a-worlds-processes-apart.md)). `Sentry::new` makes every record free.
4. **A slot names a pipe by a `u16`,** and a socket's two pipes by two.
5. **The wait words are 577:** 511 pipes, 64 processes, the lock word and the poll word, in 2,308 bytes below the tables, which the sentry's and the host's const assertions check.
6. **The buffers take 16 blocks** of the sentry's area, 32 MiB of addresses, still backed a block at a time; the records of the address spaces follow them.

### Results

Measured with ledgerbook on 2026-12-12 on the Apple M5 Pro, load average 2.7 to 3.0. The specs are in the organisation's `measurements/belljar/step-6p`. The before is ADR dpzs's commit (`376f1bd`), built in a worktree and run interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| 63 commands at once from Node (`exec`, each through the shell), the whole command, in a world against `docker run` of the same root, 10 runs each | world 94.2 ms (82.8 to 96.5), Docker 172.5 ms (162.4 to 179.5); before, a world refused the 21st | `20261211T231822-5c3b` |
| 20 commands at once, the same way | world 76.3 ms (73.2 to 87.1), Docker 158.6 ms (150.6 to 166.0) | `20261211T231822-5c3b` |
| A pipe's cost (`pipes bench 10000`): a 4 KiB write and read, and a round trip of a byte between two threads, release | after against before: 78,963 / 78,405 ticks and 1,892,555 / 1,759,543 ticks; both within the noise (the round trips' spreads, 0.97 to 2.10 million, overlap) | `20261211T231754-d87e` |
| A world's start, back to back (median of 101), release | after 347.7 µs against before 359.4 µs: within the noise | `20261211T231803-faf4` |
| `null_call`, `read_and_seek`, `fstat`, `open_missing`, 100,000 each, debug | after against before: 66,763 / 65,787; 150,612 / 147,041; 89,903 / 84,198; 137,709 / 134,821: each within the noise | `20261211T231807-8d6b` |
| An open and a close of a file or folder, 100,000 each, debug: `open_close_in_folder`, `open_close_folder`, `open_close_two_names` | after against before: 282,367 / 253,778 (+11%); 255,443 / 229,083 (+12%); 358,660 / 326,179 (+10%), the spreads apart | `20261211T231807-8d6b` |
| The whole read of `ws-100000`, debug, 20 runs each | after 543,322 against before 511,383 ticks (+6.2%, the spreads apart); the whole command's wall time 139.8 against 138.9 ms | `20261211T231815-5de0` |

- **Processes are now the limit:** 64 commands at once make the 64th `spawn` fail with `EAGAIN`, checked by hand on 2026-12-12.
- **An open and a close cost about 12 ns more in a world, and it is not explained.** The cost is the same whatever was varied, each measured with ledgerbook against the before on 2026-12-12: 127 pipes in place of 511 (`20261211T230723-07b2`); the old `u128` of bits (`20261211T230851-30e0`); pipes named by a `u8` (`20261211T230923-350c`); the records inside the sentry (`20261211T230655-0555`); the bits and the poll word in the sentry (`20261211T231402-f607`); the table's fields at the before's offsets (`20261211T231456-b44d`); the sentry's fields in their declared order (`20261211T231550-ac00`); the sentry's state, the table and the read set each on a page of its own (`20261211T231053-52ce`, `20261211T231717-8bf9`); every function of the sentry aligned to 64 bytes, before and after (`20261211T231136-9750`); the close's rare branches kept out of line (`20261211T231623-c763`). The after built from the before's source matched the before (`20261211T231000-4d31`), so the two builds are comparable. On the host, the same sentry code opens and closes in 53.4 against 51.6 ns (release, one million each, a scratch test not kept). A lookup that finds nothing (`open_missing`) is not slower, so the cost is in making and closing a description. Finding it needs a profile of the sentry in a world, which no tool here gives.

### Tests

- `tests/pipes.rs` of `belljar-linux`: 511 pipes, each with only its read end, then `ENFILE`, with a block backed for each 32; 255 socket pairs and then `ENFILE`; threads waiting on pipe 300 and on pipe 510, and a `poll` waiting on pipe 510, are woken lowest bit first and the poll word last, once each (`waiters_on_the_last_pipes_and_on_the_poll_word_are_woken_in_order`).
- Every other test of the workspace passes unchanged, the hypervisor's included; `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) ran on 2026-12-12 and passed.

Not verified: Linux's and Windows' behaviour; why an open and a close cost more in a world.

## Consequences

- A harness on Node runs up to 63 commands at once, in about half of Docker's time for the same root; a world's 64 processes are its limit.
- A world that opens and closes many files reads them 6% slower in a world than before this ADR, for a reason not found; the walk's gate ([ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)) is missed by more. It is the first of the next steps.
- The table apart from the sentry grows by 12 KiB, in `.bss`; the sentry keeps 64 bytes of bits.
- **Breaking:** a memory that holds the pipes' bytes (`SliceMemory::with_pipes`) needs 32 MiB for them; one sized for 127 pipes leaves every `pipe2` refused with `ENOMEM`. The guest's sentry sizes its buffers from the constants, so a world is not affected.

## Alternatives considered

- **Keep the pipes' records in the sentry.** 9 KiB more for a sentry built on its stack at every world's start, and the cost above was the same there. Rejected.
- **Pipes from the pool with no fixed number.** No limit but memory, but a pipe would need a table to find it, and the wait words a range of their own. 511 hold what the descriptions allow. Rejected for now.
- **255 pipes.** Enough for 42 commands, not for 63, the most the processes allow. Rejected.
