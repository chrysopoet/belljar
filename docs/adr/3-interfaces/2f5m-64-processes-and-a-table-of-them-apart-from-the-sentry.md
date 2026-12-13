+++
id = "2f5m"
title = "64 processes, and a table of them"
date = 2026-12-11
needs = ["srkc", "pae9", "naan", "aunw", "hqmp"]
amends = ["pae9", "hqmp"]
supersedes = []

[[claims]]
id = "c1"
text = "A world runs 64 processes, refuses the next with EAGAIN, and takes another once one is reaped"
check = "test crates/belljar-linux/tests/processes.rs::a_world_has_64_processes"

[[claims]]
id = "c2"
text = "A world runs 63 children of one process, each in its own space after execve, and refuses a 64th"
check = "test crates/belljar-hvf/tests/processes.rs::a_world_holds_64_processes_and_refuses_the_next"

[[claims]]
id = "c3"
text = "A world asks for a space's records only once a fork makes a space of its own"
check = "test crates/belljar-linux/tests/processes.rs::a_world_asks_for_the_spaces_records_only_when_a_process_needs_a_space"

[[claims]]
id = "c4"
text = "A table of zeroes serves one sentry after another, with every descriptor free in each"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claims]]
id = "c5"
text = "The wait words lie after the clone frames and before the page tables, outside the program's memory"
check = "test crates/belljar-hvf/src/layout.rs::the_wait_words_lie_in_free_words_of_the_sentrys_block"

[[claims]]
id = "c6"
text = "A page table is taken as an address space only for a number from 1 to 64"
check = "test crates/belljar-hvf/src/layout.rs::only_a_table_in_range_with_an_asid_of_a_forked_space_is_one"

[[claims]]
id = "c7"
text = "A fork that runs out of page tables leaves its parent as it was"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_that_runs_out_of_tables_leaves_the_parent_as_it_was"

[[claims]]
id = "c8"
text = "Twenty commands at once from Node, each through the shell, all complete"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_what_a_harness_needs"
+++
# ADR 2f5m: 64 processes, and a table of them

## Context

[ADR hqmp](hqmp-127-pipes-backed-a-block-at-a-time.md) left processes as a world's limit: 16 (`MAX_PROCS`), so Node ran 15 commands at once and the sixteenth was `EAGAIN`. A harness runs a test runner's workers, a search and a build side by side, and a shell pipeline is a process for each command, so 15 is too few.

Facts, checked on 2026-12-11 on the after's code unless said:

- A process holds a thread slot at least, and a world has 64 (`MAX_THREADS`, [ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md)). More processes than slots could never all run.
- The sentry's 2 MiB block held, before this change: its code and statics up to `0x400B_DDE8`, against the limit of `0x4010_0000`. Of those, the records of the address spaces ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)) were 128 KiB, a `Heap` of 8,272 bytes for each of 16 spaces. 64 records, 529 KiB, do not fit.
- The page tables lay from `0x4018_0000` to `0x401F_0000`: 112 tables. Every space of its own takes three or more. `0x4010_6240` to `0x4018_0000`, after the wait words, was unused.
- A process's record (`Proc`, 872 bytes) and its signals (`Signals`, 2,824 bytes) were part of the `Sentry` value. With 64 processes the `Sentry` is 274,480 bytes. `sentry_start` builds it on its stack and moves it into its static: the compiler builds it in a temporary, whatever the shape of the expression (a frame of 274 KiB was seen with the builders in one expression). The sentry's stack is 64 KiB, above the tables.
- Even before this change, that frame was about 100 KiB, deeper than the stack: it lay over the top tables while the sentry started. No table there was in use yet, and a call's frame is at most about 9 KiB, so nothing was overwritten, but nothing checked it.

## Decision

1. **64 processes** (`MAX_PROCS`), as many as thread slots. A const assertion keeps `MAX_PROCS` at most 64 and at most `MAX_THREADS`, because a process is a bit of a `u64` and a slot. The processes' bit sets (the waiters to wake, a signal's targets) are `u64`.
2. **The spaces' records are the memory's.** `Memory::space_records` gives them, `MAX_PROCS` or more; it replaces `Sentry::with_spaces`. The sentry asks for them when a process first needs a space of its own (a `fork`, or an `execve` in a space it shares), and whenever it moves between spaces. The default has none: a world has one space, as before.
   - The guest's memory keeps them in a block of the sentry's area after the pipes' blocks (`RECORDS_VA`), only EL1 reaches it, and it backs the block at the first ask. A world of one process backs nothing more. A const assertion keeps the 64 records in the block.
   - `SliceMemory::with_records` gives a test's records, and `records_asked` counts the asks.
3. **The table of processes is apart from the sentry.** `Processes` holds each process's record and signals, and `Sentry::new` takes it as its fourth argument. `Processes::NEW` is all zeroes (a free process's state is the tag 0, `#[repr(u8)]`), so a static of it lies in `.bss` and takes no room in a binary. `Sentry::new` marks every entry free and writes PID 1's alone, so a table may be given to one sentry after another.
   - In the guest, the table is a static in `.bss`, which the host zeroes for each world. The `Sentry` is 37 KiB, and `sentry_start`'s frame 43 KiB, inside the stack's 64 KiB.
   - `sentry_start` checks its stack pointer: below `TABLES_END` it faults, so a sentry that grows over the tables again stops every world at its start, in every test, instead of writing a table.
   - The sentry's state is a `MaybeUninit` with a flag, not an `Option`, so it is zeroes and lies in `.bss` too. The binary the host copies into each world is 193 KB, from 293 KB before.
4. **232 page tables.** The tables start at `0x4010_8000`, after the wait words, and end at the stack as before. `TABLES_FREE` has a bit for each. The host's `layout::is_space` accepts an ASID of 1 to 64.
5. **The wait words** are 192: 127 pipes, 64 processes and the poll word. They end before the tables, which a const assertion checks in the sentry and in the host's layout.
6. **Pipes stay at 127.** Node takes 3 and each command through `exec` 6, so 20 commands at once now take 123 pipes, and the 21st is `ENFILE`. Pipes are a world's next limit, a step of their own.

### Results

Measured with ledgerbook on 2026-12-11 on the machine of [ADR k3pn](k3pn-process-groups-and-sessions.md), load average 2.6 to 3.2. The specs are in the organisation's `measurements/belljar/step-6k`. The before is ADR hqmp's code (`e4ffd51`), built in a worktree and run interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| 20 commands at once from Node (`exec`, each through the shell), the whole command: in a world, against `docker run` of the same root, 10 runs each | world 76.5 ms (70.7 to 85.6), Docker 158.5 ms (146.8 to 171.2); before, a world refused the sixteenth | `20261211T205459-9246` |
| A world's start, back to back (the `start` example, median of 101 worlds), release | after 345.6 µs (336.8 to 378.7) against before 357.9 µs (344.2 to 382.8): within the noise | `20261211T205444-1190` |
| A world's first start | after 5.31 ms against before 5.34 ms: within the noise | `20261211T205444-1190` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug | after against before: 64,086 / 63,582; 83,416 / 81,735; 143,352 / 143,503; 227,095 / 228,565 ticks. Each is within the noise | `20261211T205506-a652` |

- The world of 20 commands holds 243 MiB at its peak (`tree_peak_footprint`, 240 to 252). Docker's figure is its client's alone, so the two are not compared.
- With the process table inside the sentry (the first build of this ADR), a world's start back to back was 65 µs slower than the before: 479 against 414 µs (`20261211T204337-507f`), and still 450 against 384 µs with the sentry's state in `.bss` (`20261211T204701-a3b2`). A probe of the same code with `MAX_PROCS` 16 was 403 µs, against 491 µs with 64 and 359 µs before (`belljar-step-6k-start-probe`, `20261211T204852-bdf7`): the cost grew with the size of the sentry that `sentry_start` built and moved. Decision 3 removed it.
- Checked by hand on 2026-12-11, in the Node root of step 6h: a shell starts 62 `sleep` commands in the background and runs one more, 64 processes, each a dynamic program forked with its own copy of the tables; a 64th background command is `Cannot fork`.

### Tests

- `tests/processes.rs` of `belljar-linux`: 63 children and then `EAGAIN` (`a_world_has_64_processes`); a world asks for the spaces' records only once a `fork` makes a space, not for a child that shares its parent's. Every test now gives its sentry a table of processes.
- `tests/processes.rs` of `belljar-hvf`: 63 children, each in a space of its own after its `execve`, then a 64th refused with `EAGAIN`, then all reaped with their statuses, on the hypervisor.
- `tests/fork.rs` of `belljar-hvf`: the first `fork` takes the records' block besides its three, and keeps it after the child is reaped; a fork that runs out of tables now spreads its parent over 120 GiB, as 80 no longer exhaust 232 tables.
- `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) runs 20 commands at once in place of 15. Ran on 2026-12-11: passed.

Not verified: Linux's and Windows' behaviour.

## Consequences

- A harness on Node runs up to 20 commands at once; pipes are now the limit. A shell or a program that forks runs up to 63 children.
- **Breaking:** `Sentry::new` takes a `&mut Processes`; `Sentry::with_spaces` is removed, and a memory gives the records through `Memory::space_records`.
- A world that makes a space of its own holds one more 2 MiB block for the records, until it ends.
- The binary copied into each world is a third smaller, and the sentry starts on its own stack.

## Alternatives considered

- **Keep the process table in the sentry.** It cost 65 µs at each world's start, measured above, for every world, most of which run one process. Rejected.
- **Build the sentry in place in its static.** The compiler made a temporary whatever the expression, and a builder that writes fields through a pointer would need code that is not safe in `belljar-linux`. Rejected.
- **Keep the spaces' records as a static.** 529 KiB do not fit below the control block. Rejected.
- **Page tables from the pool.** No limit but the pool, but the host would have to trust tables outside the sentry's block when it reads a program's memory (`layout::translate`). 232 tables hold 64 processes of a dynamic program, checked above. Rejected for now.
- **32 processes.** Fewer to keep, but a world could not run as many processes as threads, and Node's 20 commands already take 21. Rejected.
- **Raise the pipes in the same step.** They are a table of their own, with their own blocks and tests. Kept for its own step.
