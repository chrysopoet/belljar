+++
id = "gnmn"
title = "More open files: 256 descriptors"
date = 2026-12-11
needs = ["dpam", "5gf9", "auge"]
amends = ["dpam", "5gf9"]
supersedes = []

[[claims]]
id = "c1"
text = "A world holds files open until its descriptor table is full, the next open is refused as too many open files, and closing one makes room for exactly one"
check = "test crates/belljar-linux/tests/limits.rs::a_world_holds_fds_files_open_and_the_next_open_is_emfile"

[[claims]]
id = "c2"
text = "Each descriptor's close-on-exec mark is kept and read back for every descriptor of the table, and a descriptor past the table is a bad descriptor"
check = "test crates/belljar-linux/tests/limits.rs::the_close_on_exec_mark_is_kept_for_every_descriptor"

[[claims]]
id = "c3"
text = "A child and its parent share the world's open descriptions, so a child's opens stop when the world's count of them is full"
check = "test crates/belljar-linux/tests/limits.rs::the_worlds_descriptions_are_shared_by_its_processes_past_256"
+++
# ADR gnmn: More open files: 256 descriptors

## Context

With [ADR auge](../2-design/auge-a-program-linked-low-and-the-sentrys-own-area.md) the build gate's `cargo build` of two small projects runs in a world. A third project, carboy's workspace with 17 vendored crates (`measurements/belljar/step-6b`), stopped at the link of a build script: `ld: cannot find …: Too many open files`, `collect2: error: ld returned 1 exit status`.

Facts, read from the code and measured on 2026-12-11:

- A process has `FDS` descriptors (64, each numbered below `FDS`), each naming one of `FDS` open-file descriptions that every process of the world shares ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md), [ADR 5gf9](5gf9-a-working-folder-and-a-umask-for-each-process.md)). `cargo` runs one `rustc` for each processor (15 here), each holding a dozen files and pipes; `ld` opens every library of a link. The 64 descriptions of the world ran out.
- `Option<u8>` holds a description's number up to 255; the close-on-exec marks are one `u64`, a bit for each descriptor; each description has a path of `PATH_MAX` bytes in the layer's zone (`LayerZone::PATHS_LEN`, 256 KiB for 64), which the host sizes from the constant.
- Linux's own default soft limit is 1,024 and `prlimit64` reports `FILES_LIMIT`, which is `FDS`.

## Decision

1. **`FDS` is 256,** for the descriptors of a process and for the descriptions of the world. `FILES_LIMIT` follows it, so `prlimit64` tells a program 256, and `EMFILE` is the answer past it.
2. **The close-on-exec marks are `FDS / 64` words,** set, cleared and read by descriptor number; `execve` closes every marked descriptor.
3. **Nothing else is bounded by it:** the layer's zone for descriptions' paths is 1 MiB (it was 256 KiB), the world's pipes (31) and processes stay as they were.
4. **Not carried:** more than 256 open files; a limit set by a program (`prlimit64` accepts a new value and ignores it, as before).

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5q`; the before is the merge of ADR auge (`398fee7`), built in a worktree, and interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| The whole read of `ws-100000`, debug, 20 runs each, three sittings | after 501,969, 498,168, 498,498 against before 500,154, 499,833, 500,583: within the noise (−0.4% to +0.4%), under the gate of 520,000 (ADR auge decision 6) | `20261211T044621-57b5`, `20261211T044640-779d`, `20261211T044655-dd78` |
| `null_call`, `open_close_in_folder`, `read_and_seek`, `fstat`, 100,000 each, debug, two sittings | `null_call` 62,580 and 62,450 against 65,197 and 65,475, `open_close_in_folder` 226,247 and 224,873 against 231,861 and 231,211 (both faster, ranges apart: the layout of the build, not the change); `read_and_seek` and `fstat` within the noise | `20261211T044710-448e`, `20261211T044720-eb0b` |

By hand, on the same day, the build of carboy's workspace in a world, which stopped with `Too many open files` at each run before this ADR, ended with status 0 in 7 of 8 runs at `-j2` and 8 of 8 at `-j1`, and in 8 of 10 in the gate's measurement; each other run ends in a `rustc` that panics at its arguments (below).

### Tests

- `tests/limits.rs` of `belljar-linux`: a world opens `FDS - 3` files and the next is `EMFILE` (the last descriptor is 255), closing one makes room for one; the close-on-exec mark is kept for each of the 253 descriptors opened with or without `O_CLOEXEC`, set and cleared on the last, and a descriptor past the table is `EBADF`. `tests/cwd.rs` and `tests/pipes.rs` follow the constant.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c`'s new `stress` case: 8 threads of one process each fork and `execve` the program 40 times at once, with 24 arguments and 3 environment words each that the child checks, while the threads write memory. It passes (3,600 starts at 12 threads, over four runs). It is the pattern of `cargo`'s starts, and does not reproduce the failure below.

Not verified: the intermittent `rustc` failure; the gate's timing (below).

## Consequences

- A parallel build's tools open the files they need: carboy's build runs to its end in a world in most runs.
- A process's tables grow: 256 descriptors a process, 256 descriptions for the world, 1 MiB of paths in the layer's zone.
- The build gate, measured with `measurements/belljar/step-6b/build.toml` (10 runs each, a cold target for each, interleaved; the host is `cargo` 1.100.0 on macOS building for macOS, the world is `cargo` 1.100.1 for Linux with `gcc` and `ld`): `tools/fsworkload` 631 ms on the host against 723 ms in a world (+14.7%), `tools/prmerge` 749 ms against 821 ms (+9.6%), carboy's workspace 1,448 ms against 2,027 ms (+40%, the 8 of 10 runs that passed): **the gate of 25% is met by the two small projects and not by the larger one** (batch `20261211T043945-d7d6`). The world's start with the image's pages cold is slower still (the first run after the image is written: 1.5 s against 0.76 s for `prmerge`).
- The intermittent failure: in 2 of 10 to 3 of 8 runs of the carboy build at `-j2` or more, a `rustc` panics in `getopts` ("this long-format option was given no name") before it compiles, so it was started with an argument that begins with `--=`; at `-j1` 8 of 8 passed. It depends on parallel starts, and is the next work.

## Alternatives considered

- **Descriptions apart from descriptors** (more descriptions than descriptors, or the reverse). Two constants and a table of indexes of 16 bits; 256 of each is enough for the gate and keeps one number.
- **1,024, as Linux's default.** Four times the paths zone again (4 MiB) and the tables for each of the 16 processes; no measurement needs it.
- **Run the build with `-j1`.** The gate is a build as a developer runs it; the host uses every processor.
