+++
id = "auge"
title = "A program linked low, and the sentry's area"
date = 2026-12-11
needs = ["p3p8", "srkc", "72jc", "dpam", "vaev", "se77"]
amends = ["p3p8", "srkc", "72jc", "dpam", "vaev"]
supersedes = []

[[claims]]
id = "c1"
text = "A fixed program is placed in the range that holds its lowest segment, a movable one in the first range, and an address outside both ranges is refused"
check = "test crates/belljar-linux/src/elf.rs::a_fixed_program_goes_in_the_range_of_its_lowest_segment_and_a_movable_one_in_the_first"

[[claims]]
id = "c2"
text = "A fixed program linked at 0x400000 goes in the low range, a movable one in the first range, and an address below both or in the gap between them is refused"
check = "test crates/belljar-hvf/src/elf.rs::a_fixed_program_goes_where_its_lowest_segment_is_and_a_movable_one_in_the_first_range"

[[claims]]
id = "c3"
text = "A dynamic program linked low has its interpreter placed after it in the low range"
check = "test crates/belljar-hvf/src/elf.rs::a_dynamic_program_linked_low_has_its_interpreter_after_it_in_the_same_range"

[[claims]]
id = "c4"
text = "A heap keeps both program ranges, listed higher first, whichever range it was made in"
check = "test crates/belljar-linux/src/heap.rs::a_heap_has_its_two_ranges_higher_first_whichever_it_was_made_in"

[[claims]]
id = "c5"
text = "A second program range that meets the first range or the window is refused"
check = "test crates/belljar-linux/src/heap.rs::a_second_range_that_meets_the_first_or_the_window_is_refused"

[[claims]]
id = "c6"
text = "A restart into the other range moves the break there and keeps both ranges, and a plain restart stays in its range"
check = "test crates/belljar-linux/src/heap.rs::a_restart_moves_to_the_other_range_and_keeps_both"

[[claims]]
id = "c7"
text = "A program linked at 0x400000 runs and ends with its status, as the same code above the block does"
check = "test crates/belljar-hvf/tests/low.rs::a_program_linked_at_0x400000_runs_and_ends_with_its_status"

[[claims]]
id = "c8"
text = "A program linked at 0x400000 has a working break and mappings"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_has_a_break_and_mappings"

[[claims]]
id = "c9"
text = "A program linked at 0x400000 runs eight threads and its own checks pass"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_runs_threads_whose_sentry_stacks_are_in_the_sentry_area"

[[claims]]
id = "c10"
text = "A fork of a program linked at 0x400000 leaves each side seeing only its own writes"
check = "test crates/belljar-hvf/tests/low.rs::a_low_program_forks_and_each_side_sees_only_its_own_writes"

[[claims]]
id = "c11"
text = "An execve from a low program to one above, from one above to a low one, and from low to low each gives the new program clear registers and the arguments given"
check = "test crates/belljar-hvf/tests/low.rs::execve_goes_from_a_low_program_to_one_above_and_back"

[[claims]]
id = "c12"
text = "The sentry's area starts above the thread stacks and ends below the physmap"
check = "test crates/belljar-hvf/src/layout.rs::the_windows_do_not_overlap"
+++
# ADR auge: A program linked low, and the sentry's area

## Context

After [ADR se77](../6-quality/se77-what-real-programs-found-signal-returns-device-reads-int-arguments-and-copies.md) the toolchain's own `cargo build` in a world got as far as the link of its binary, and stopped there: `cc` is `aarch64-linux-gnu-gcc-14`, an `ET_EXEC` linked at 0x400000, and `execve` answered `ENOEXEC`, because a program's addresses start at 0x4020_0000 (`PROGRAM`, [ADR p3p8](p3p8-program-memory-backed-on-first-touch.md)). The same holds for every Debian compiler program (`gcc`, `collect2`, `cc1`) and for every program built with `-static -no-pie`, which is linked at 0x400000 by default, Go's among them.

Facts, read from the code and the files on 2026-12-11:

- `file` reports the driver as `ELF 64-bit LSB executable`; its first segment is at 0x400000.
- The first GiB of the program's tables (level 1 entry 0) is not free: it holds the sentry's own memory that only EL1 reaches, which every space shares: the stack of each thread, a 2 MiB block at `slot * 2 MiB` (2 MiB to 128 MiB, [ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)), and the pipes' block at 0x3FE0_0000 ([ADR dpam](../3-interfaces/dpam-descriptions-pipes-and-duplicates.md)). A program at 0x400000 would be on the stack of the second thread.
- The sentry's block (2 MiB at 0x4000_0000) lies between the first GiB and `PROGRAM`, and is in the level 1 entry the program's own memory is in. A range that spans it would let a pointer name the sentry, so the sentry's own `in_program` check must keep it out.
- The heap keeps one range for a program's segments and break (`floor` to `brk_limit`), and `execve` restarts it in the same one ([ADR 72jc](../3-interfaces/72jc-execve-the-sentry-loads-a-program.md)).
- A write to descriptor 1 or 2 may go through the ring, whose host side accepts a buffer only from `PROGRAM.0` up; a buffer below it is refused.

## Decision

1. **A second program range, `PROGRAM_LOW`, is `0x20_0000` to `0x4000_0000`:** below the sentry's block, with the first 2 MiB left unbacked so a null pointer still faults. The range above the block, `PROGRAM`, stays as it was.
2. **A fixed program (`ET_EXEC`) goes in the range that holds its lowest segment; a movable one (`ET_DYN`) in `PROGRAM`.** Its interpreter is placed after it, on the next 2 MiB boundary, in the same range. A fixed program whose lowest segment is in neither range, or whose segments leave the range, is `ENOEXEC` (the host: `SegmentOutside`). `belljar_linux::elf::range_for` makes the choice, so the host's first load and the sentry's `execve` follow one rule.
3. **The break starts above the program in its range and ends at the range's limit** (0x4000_0000 for the low range, so at most about 1 GiB). The heap keeps the other range (`with_other_range`, 8 bytes, since both are below 4 GiB), `program_ranges` lists both, higher first, and `restart_in` restarts in either: an `execve` from a program in one range to a program in the other moves the heap, and a plain `restart` stays where it was. The sentry makes its heap in the range the host loaded the program in, which it reads from the heap's base.
4. **The sentry's own area moves to `SENTRY_AREA`, 0x72_0000_0000:** the thread in `slot` has its stack in the block `slot` blocks in, and the pipes' block follows the 64 slots (`SENTRY_AREA + 64 * BLOCK`). Its level 1 entry is the one every space shares, in place of entry 0. Entry 0 is a program's entry like any other: a `fork` copies it and makes its blocks copy on write, and a space that ends gives it back (the loops of `fork_space`, `undo_fork` and `drop_space` start at 0). The area is above `STACK_END` and below the physmap, and only EL1 reaches it (no `AP_EL0`), as before.
5. **`in_program` accepts both ranges,** in the sentry and in the host's `layout`, the low one last, so a pointer in the other two answers as it did. A write through the ring is taken only for a buffer from `PROGRAM.0` up; a buffer below it goes to the host as an ordinary call.
6. **The debug walk's gate is amended: 500,000 ticks becomes 520,000** ([ADR vaev](../3-interfaces/vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) decision 10, as it amended 480,000). The change costs the walk 1.2% to 2.1% (Results); 520,000 is 3.4% above the highest median measured with it. The gate is checked at each ADR as before, and the next ADR on the call path must say what it costs.
7. **Not carried, and said so:** a program linked below 2 MiB (such as 0x10000) or in the sentry's block, and a fixed program above 0x8000_0000, which is the image's.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5p`, load average 3 to 4 from other work; the before is the merge of ADR se77 (`055634e`), built in a worktree, and interleaved with the after. The cost is not from the field or the second range's code alone, and the form of the check was settled by trying three:

| Form of `in_program`'s third clause | The walk, debug, 20 runs each, median after against before | `fstat`, 100,000, debug, median after against before | Batches |
|---|---|---|---|
| Inline (kept) | 500,149 against 494,166; 503,034 against 492,555: **+1.2% and +2.1%** (an earlier build with a 32-byte field: 501,740 against 493,760, 500,798 against 494,634, 499,763 against 493,000) | 82,585 against 82,752, 83,077 against 82,050: within the noise; `null_call` 65,946 against 65,745 and 65,542 against 65,406 | `20261211T042703-1866`, `20261211T042719-49db`, `20261211T042731-b45f`, `20261211T042741-a13b`; `20261211T042025-f46f`, `20261211T042125-6021`, `20261211T042136-5629` |
| Out of line and cold | 497,466, 498,438, 499,264 against about 494,000: +0.5% to +1.2% | 91,440 against 82,186, 91,011 against 82,640: **+11%**, the ranges do not overlap | `20261211T042414-d904`, `20261211T042429-2a77`, `20261211T042441-58cc`; `20261211T042515-7fcb`, `20261211T042525-6ca7` |
| Out of line, not cold | 502,453, 501,946 against about 493,000: +1.9% | 91,749 against 81,965, 92,368 against 83,279: +11% | `20261211T042604-31e7`, `20261211T042621-4eed`; `20261211T042632-31ba`, `20261211T042642-5abd` |

The two out-of-line forms are slower on `fstat` for no reason in the code that runs (the stack's address is in the second range, so the third clause is never reached), so the cost is the code's layout, and the inline form is kept: no call is slower, and the walk is +1.2% to +2.1%. The per-call costs of `open_close_in_folder`, `read_and_seek` and `null_call` are within the noise in the batches of the kept form. The release build was not measured: the gate and the spec are the debug walk's.

By hand, on the same day: the toolchain's `cargo build --release --offline` of `tools/fsworkload`, with its toolchain and userland from a root made from the Linux container's (`measurements/belljar/step-6a/make-root.sh`, a stand-in for potion's packs, 952 MB), run by `dash` in a world with a layer, ends with status 0 in 1.9 s with the world's start, `cargo` reporting `Finished release` after 0.87 s: `rustc` compiled the crate, and `gcc`, `collect2` and `ld` linked it (before this ADR it stopped at `execve` of `cc`). The timed comparison with the host is the next ADR.

### Tests

- `heap.rs` (unit): both ranges listed higher first whichever the space was made in, a second range that meets the first or the window or is not aligned is refused, a restart moves to the other range and keeps both, and a plain restart stays. `elf.rs` (unit): `range_for` for a fixed program in each range, a movable one, an address below both, in the gap and at the sentry's block, an empty range and no range.
- `elf.rs` of `belljar-hvf` (unit): a fixed program placed in the low range, a movable one in the first, the outside refused, a dynamic program linked low with its interpreter after it in the low range.
- `tests/low.rs` of `belljar-hvf`, on the hypervisor, with `exit_status`, `heap`, `threads`, `fork`, `exec` and `args` linked at 0x400000 (`programs/low.ld`, checked as an `ET_EXEC` with entry 0x400000): the status and output; a break and mappings (the heap's 20 checks); 8 threads joined (their stacks are in the sentry's area); `fork`'s `private`, `many`, `tables` and `exec` cases; `execve` from a low program to one above, from one above to a low one, and low to low, each with the registers clear and the arguments as given. They fail before this ADR with `SegmentOutside`.
- The existing 348 tests of the workspace pass, among them the 63-thread, fork and pipe tests, which run on the moved area; `tests/dynamic.rs` with `--ignored` (real Debian programs, coreutils and `bash` from the userland pack) passes. `crosscheck`: see the pull request.

Not verified: a real compile of C in a world (`gcc a.c` ends at `waitid`, call 95, which is not answered: the next ADR), the world's `cargo build` against the host's, the program's speed in the low range (the same code and tables as the high one), Windows behaviour (crosscheck only builds and lints).

## Consequences

- A program built the usual way, without `-pie`, runs, and so does one that `execve`s one: the compiler programs, Go's static binaries, a `cargo build`'s link.
- A low program's break has at most about 1 GiB, and its segments and interpreter must fit in the range below the sentry's block.
- The sentry's own memory is at an address that no program can name, as before, in a level 1 entry of its own, and no longer in the first GiB.
- The walk costs 1.2% to 2.1% more in debug; the gate is 520,000.
- A write from a low buffer to descriptor 1 or 2 does not use the ring.

## Alternatives considered

- **One range from 0x20_0000 to 0x8000_0000.** It contains the sentry's block, so a pointer into it passes `in_program` and a `read` could overwrite the sentry.
- **Leave the stacks and pipes in the first GiB and put the low range after them (0x800_0000 up).** A program at 0x400000 is below it; the default is the thing to support.
- **Per-process range checks in `in_program` (from the heap), not constants.** One more load on every call that checks a pointer, and `in_program` has no heap.
- **Refuse programs linked low and use a linker that does not need them.** `ld` runs, but `rustc` passes `cc`-style arguments and the C runtime's files, so it needs the driver; the driver is the program that cannot be changed without a different gcc, and Go's static programs would still not run.
- **Out of line forms of the check.** Measured above: slower on `fstat`.
