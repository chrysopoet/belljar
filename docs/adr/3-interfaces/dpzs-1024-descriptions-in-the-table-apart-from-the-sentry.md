+++
id = "dpzs"
title = "1,024 descriptors in their own table"
date = 2026-12-11
needs = ["rncn", "dpam", "pae9", "vaev", "5gf9", "gnmn", "ta8g", "2f5m", "kvru"]
amends = ["gnmn", "2f5m"]
supersedes = []

[[claims]]
id = "c1"
text = "A world holds 1,024 descriptors, and the open past the last is refused with EMFILE"
check = "test crates/belljar-linux/tests/limits.rs::a_world_holds_fds_files_open_and_the_next_open_is_emfile"

[[claims]]
id = "c2"
text = "Descriptions of a world are shared by its processes past 256 and run out together at the world's limit"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"

[[claims]]
id = "c3"
text = "A process's end frees only the descriptions it named, and its parent's descriptions stay open"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"

[[claims]]
id = "c4"
text = "A table of zeroes holds only free entries, so each new world starts with only the standard streams open"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claims]]
id = "c5"
text = "The close-on-exec mark given at each open is kept for every descriptor the world holds"
check = "test crates/belljar-linux/tests/limits.rs::the_close_on_exec_mark_is_kept_for_every_descriptor"
+++
# ADR dpzs: 1,024 descriptors in their own table

## Context

[ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md) gave a world 64 processes and left pipes as the next limit: Node runs 20 commands at once, and the 21st is `ENFILE`. Pipes are not the only limit behind it. Each command through `exec` holds six descriptions while it runs (its three pipe ends in Node and three in the child), so 256 descriptions for the world ([ADR gnmn](gnmn-more-open-files-256-descriptors-and-descriptions.md)) end at about 38 commands, even with more pipes.

Facts, read from the code on 2026-12-11:

- The 256 descriptions are part of the `Sentry` value (`descs: [Option<Desc>; FDS]`, about 12 KiB), and so are the running process's descriptors and close-on-exec marks. The sentry is made on its 64 KiB stack ([ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md), decision 3). Four times the descriptions would not fit there.
- A slot borrows the image's bytes: `Slot::File { data: &'a [u8] }`, `Slot::Node { image_data: Option<&'a [u8]> }`. The table apart from the sentry (`Processes`) has no lifetime: a test keeps it beside the image it runs, and the guest keeps it in a static. A table of borrowing slots could not be kept that way.
- The running process's descriptors are copied out of the sentry and another process's copied in at each call from a different process (`enter_process`): 512 bytes each way today, 2 KiB each way with 1,024 descriptors of a `u16`.
- An index of a description is a `u8` in the descriptors, the working folders and an epoll entry. A lock already names its description with a `u16` ([ADR kvru](../5-control/kvru-locks-that-keep-a-worlds-processes-apart.md)).
- Linux's default soft limit of open files is 1,024.
- The host zeroes the whole sentry's 2 MiB block between worlds, so what lies in `.bss` costs a world's start nothing.

## Decision

1. **`FDS` is 1,024,** for a process's descriptors and for the world's descriptions, as one number ([ADR gnmn](gnmn-more-open-files-256-descriptors-and-descriptions.md), decision 1). `prlimit64` reports it, and `EMFILE` is the answer past it.
2. **A slot names its file by the image entry's number, not by its bytes.** `Slot` has no lifetime. A read, a seek from the end, a map of the file and a lock's size look the bytes up in the image by the number. A layer node opened while the layer had no change keeps a flag that its bytes are the image's, in place of the borrowed bytes.
3. **The sentry keeps the bytes of one file:** the image file last opened or read, by its number. An open has the entry from its lookup, so it keeps that file's bytes, and the reads that follow look nothing up. The image does not change while a world runs, so the kept bytes are always the file's. This answers the question the ADR was proposed with (below).
4. **The descriptions are in the table apart from the sentry,** `Processes`, beside the processes and the locks. A description whose count of names is 0 is free, and the first kind of slot is a file (`Slot` is `#[repr(u8)]`), so a table of zeroes is a table of free descriptions and lies in `.bss`. The count is a `u32`, as 64 processes may each name one description 1,024 times.
5. **A process's descriptors and marks are in its record only.** The sentry reads the running process's from the table, and copies nothing when another process calls; a process's end closes its descriptors in its own record. A descriptor is a `u16`: 0 is closed, and otherwise the description's index plus one, so a record of zeroes has none open. The working folder, the `umask` and the program's path stay as [ADR 5gf9](5gf9-a-working-folder-and-a-umask-for-each-process.md) keeps them.
6. **An index of a description is a `u16`** everywhere: the working folders and the epoll entries.
7. **The layer's zone for paths is 4 MiB,** a path of `PATH_MAX` for each description (`LayerZone::PATHS_LEN`). The host maps it with the layer, and only the pages written are backed.
8. **Not carried:** a limit a program sets (`prlimit64` still refuses a new value), and more pipes, which are the next step.

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro, load average 3.1. The specs are in the organisation's `measurements/belljar/step-6o`. The before is `6017c0b` (after ADRs 0066 and 0067), built in a worktree and run interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| A world's start, back to back (the `start` example, median of 101 worlds), release, 10 runs each | after 345.0 µs (340.6 to 388.5) against before 345.6 µs (338.4 to 357.2): within the noise; the first start 5.44 against 5.47 ms | `20261211T225639-887f` |
| `null_call`, `open_close_in_folder`, `read_and_seek`, `fstat`, 100,000 each, debug, ticks of 24 MHz, 10 runs each | after against before: 65,593 / 63,226 (+3.7%); 245,129 / 232,924 (+5.2%); 144,557 / 142,869 (within the noise); 83,908 / 84,168 (within the noise) | `20261211T225649-1683` |
| The whole read of `ws-100000`, debug, 20 runs each | after 512,829 (508,759 to 518,527) against before 504,276 (501,229 to 517,094): +1.7%, within the noise by ledgerbook's `compare` (the spreads overlap) | `20261211T225657-8fe7` |
| The binary copied into each world | 215,872 bytes against 211,712: the table's 32 KiB of descriptions lie in `.bss` | read from the build |
| A world's footprint (`tree_peak_footprint`) | 3.19 MiB against 3.08 MiB in the walk | `20261211T225657-8fe7` |

- **The open question, answered by measurement:** with the bytes looked up at each read, `read_and_seek` was 157,140 against 143,702 ticks (+9.4%, the spreads apart, `20261211T224857-88db`) and the walk 520,310 against 500,845 (+3.9%, `20261211T225209-60f4`). Keeping the last file's bytes brought `read_and_seek` to the before's (142,947 against 143,146, `20261211T225017-15f3`); keeping them at the open, from the lookup's entry, brought the walk to +1.7% (`20261211T225538-4aa0`). Decision 3 is the result.
- **The rest is not the size.** The same code with 256 descriptions read the walk at +1.4% (`20261211T225616-5894`), against +1.7% with 1,024; the table's order (descriptions first) changed nothing (`20261211T225419-dedb`).
- **`null_call` and `open_close_in_folder` are slower in a world only.** The same calls answered on the host by the same sentry code (`SliceMemory`, release, one million each, a scratch test not kept) were as fast or faster after: an open and a close 51.6 against 53.0 ns, a read and a seek 19.2 against 19.7 ns. The 1 ns of a call and the 5 ns of an open and a close in a world are not explained.
- **The walk's gate** (500,000 ticks, [ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)) was missed by the before too on this machine under load; it needs a quiet machine, as [ADR y7fh](../8-process/y7fh-what-is-still-needed-after-the-cancel-and-the-schema-check.md) item 2 says.

### Tests

- `tests/limits.rs` of `belljar-linux`: 1,021 files open and then `EMFILE`, closing one makes room for one; the close-on-exec mark of each of the 1,021 descriptors; a parent holds 300 files, its `vfork` child closes its copies and opens until the world's descriptions end (721), its end frees them and the parent's stay open (`the_worlds_descriptions_are_shared_by_its_processes_past_256`); a `Processes` of zeroes, given to one sentry and then another, has the three streams open and nothing else (`a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another`).
- Every other test of the workspace passes unchanged, the hypervisor's included. `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group: 20 commands at once from Node) ran on 2026-12-12 and passed.

Not verified: Linux's and Windows' behaviour; why a call is about 1 ns slower in a world.

## Consequences

- A world holds 1,024 open files for a process and 1,024 descriptions in all, as Linux's default; programs that ask `prlimit64` are told 1,024. Pipes (127) are now the limit of the commands Node runs at once.
- The `Sentry` value is about 13 KiB smaller, and a call from another process copies no descriptors.
- The table apart from the sentry grows by 32 KiB of descriptions and 1.5 KiB a process, all in `.bss`, which the host zeroes with the sentry's block.
- **Breaking:** none for a caller; `Processes` holds more, and `LayerZone::PATHS_LEN` is 4 MiB, which a host sizes from the constant.

## Alternatives considered

- **Keep the slots' borrowed bytes, and give the table a lifetime.** A test keeps the table beside the image, so the table would borrow its own neighbour; the guest's static would need the image to be `'static` in the type. Rejected.
- **Name a file's bytes by their place in the image (offset and length).** No lookup at a read, but the sentry has the image only through carboy's `Image`, which gives no place of its bytes, and an image on a base has two places. Rejected.
- **More descriptions than descriptors, as two numbers.** Linux's own limit is per process, 1,024; one number keeps the tests and the schema simple. Rejected.
- **Keep the running process's descriptors in the sentry.** Each call from another process would copy 4 KiB. Rejected.
- **Look the bytes up at each read, with nothing kept.** Simplest, but `read_and_seek` was 9.4% slower and the walk 3.9% (Results). Rejected.
