+++
id = "4zv6"
title = "/proc/stat and /proc/cpuinfo, made from the world's machine"
date = 2026-12-11
needs = ["as6z", "srkc", "ta8g"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "/proc/stat has a summed cpu line, a line for each processor, and the boot time and process count"
check = "test crates/belljar-linux/src/procfs.rs::proc_stat_has_a_line_for_each_processor_in_linuxs_format"

[[claims]]
id = "c2"
text = "/proc/cpuinfo has one block for each processor, and the first block reports BogoMIPS 48.00"
check = "test crates/belljar-linux/src/procfs.rs::proc_cpuinfo_has_a_block_for_each_processor"

[[claims]]
id = "c3"
text = "A window of the text read in pieces keeps exactly the range the reader asked for"
check = "test crates/belljar-linux/src/procfs.rs::a_window_keeps_the_asked_range_of_the_text"

[[claims]]
id = "c4"
text = "Reading /proc/stat in small pieces gives each processor idle time for the time the world has run, and a read from the start or by pread gives the same text"
check = "test crates/belljar-linux/tests/procfs.rs::proc_stat_and_cpuinfo_name_each_processor_of_the_world"

[[claims]]
id = "c5"
text = "A file of /proc refuses a seek from its end and a write, and reports itself as a regular file anyone may read"
check = "test crates/belljar-linux/tests/procfs.rs::proc_stat_and_cpuinfo_name_each_processor_of_the_world"

[[claims]]
id = "c6"
text = "The files of /proc are read-only, and a path of /proc that the sentry does not make is not found"
check = "test crates/belljar-linux/tests/procfs.rs::the_files_of_proc_are_read_only_and_other_paths_are_not_made"
+++
# ADR 4zv6: /proc/stat and /proc/cpuinfo, made from the world's machine

## Context

[ADR ta8g](ta8g-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md), decision 9, found that Node's `os.cpus()` was an empty list in a world. A harness, a test runner or a build tool on Node sizes its work by it: `os.cpus().length` is the usual count of workers.

Node takes it from libuv's `uv_cpu_info`. Read on 2026-12-11 in libuv's `src/unix/linux.c` (branch v1.x):

- It opens `/proc/stat`, skips its first line, and reads each line of the form `cpu%u %llu %llu %llu %llu %llu %llu` (user, nice, system, idle, iowait, irq) until one does not match. Each line is a processor. Without the file, or with an empty one, `os.cpus()` is an empty list.
- `/proc/cpuinfo` is optional: on aarch64 each block starts `processor\t: N`, and its `CPU part` line is turned into a name from a table, or `unknown`.
- `/sys/devices/system/cpu/cpuN/cpufreq/scaling_max_freq` is optional too: the speed, or 0.

A world answers no path of `/proc` but `/proc/self/exe` ([ADR 3byb](3byb-the-small-calls-of-a-build-proc-self-exe-getrusage-linkat-fchown.md)), and an image of a root holds an empty `/proc` folder. A world tells a program it has the host's processors, through `sched_getaffinity` ([ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md)), so `os.availableParallelism()` was already right.

## Decision

1. **The sentry makes two files of `/proc`:** `/proc/stat` and `/proc/cpuinfo`, by their absolute paths, as it makes the devices of `/dev` ([ADR as6z](as6z-step-5b-a-dynamically-linked-program-runs.md)). A descriptor of one is a slot of its own kind, with its offset. Any other path of `/proc` is the image's, as before.
2. **Their text is made at each read, from the world's machine,** for the range asked: no buffer holds the whole file, and the bytes outside the range are not kept. `pread64` and `lseek` from the start or the offset work; `lseek` from the end is `EINVAL`, as a file of `/proc` has no size; `fstat` gives a regular file of size 0 that anyone may read, on a device of its own. A write is `EBADF`, an open for writing `EACCES`, a `faccessat` for writing `EACCES`.
3. **`/proc/stat`** has the summed `cpu` line, a `cpuN` line for each processor the world tells the program it has, then `intr`, `ctxt`, `btime` (the world's start, from its clock), `processes` (every `clone` since the start, threads too, as Linux counts), `procs_running`, `procs_blocked` and `softirq`. No processor time is counted, so every tick since the start, in Linux's `USER_HZ` of 100, is idle: a program that works out a use from two reads finds 0%, not a division by zero.
4. **`/proc/cpuinfo`** has a block for each processor: `processor`, `BogoMIPS` (Linux's, from the counter's frequency: 48.00 at 24 MHz), an empty `Features` line, as `AT_HWCAP` is 0 ([ADR as6z](as6z-step-5b-a-dynamically-linked-program-runs.md)), and an implementer and part of 0: the processor the world defines, not the host's ([ADR 4bc4](../1-product/4bc4-belljar-product.md#the-machine-definition)). libuv names it `unknown`.

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro. The spec is in the organisation's `measurements/belljar/step-6n`. The before is ADR kvru's code (`4d8b0b2`), built in a worktree.

| Measure | Result | Batch |
|---|---|---|
| The calls of every world, of which an `openat` that names no device now also looks for `/proc/` (`bench_calls`, 100,000 each, debug, the same program in both, 10 runs each): after against before | null call 67,217 against 67,634 ticks, `open` and `close` in a folder 247,257 against 241,849 (+2.2%), `read` and `lseek` 151,652 against 150,220, `fstat` 88,280 against 85,894: all within the noise, the spreads overlap | `20261211T221221-d0f6` |

Checked by hand on 2026-12-11 with the Node root of step 6h: `os.cpus()` in a world gives 15 processors, as many as `os.availableParallelism()`, each `{"model":"unknown","speed":0}` with idle time only. `docker run` of the same root gives 15, `unknown` and speed 0 too, as Docker's Linux names no Apple part either. Before this change, a world gave an empty list.

### Tests

- `tests/procfs.rs` of `belljar-linux`: `/proc/stat` read seven bytes at a time with four processors after 3 s, a line for each and 1,200 idle ticks summed; `lseek`, `pread64` and `fstat`; `/proc/cpuinfo` with a block for each processor; an open for writing or as a folder refused, `newfstatat` and `faccessat` of the path, and `/proc/meminfo` left to the image (`ENOENT`).
- The unit tests of `procfs.rs`: each file's text, and a window of any range of it, the end included.
- `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) gains `os.cpus()`: as many as `os.availableParallelism()`, named `unknown`. Ran on 2026-12-11: passed.

Not verified: Linux's and Windows' behaviour; a program that reads `/proc/cpuinfo` for its `Features` to choose its code (none is known to need one in a world).

## Consequences

- `os.cpus()` in Node, and any program that counts processors from `/proc/stat` or `/proc/cpuinfo`, sees the world's processors.
- The files say nothing of the host: no processor time, no model, no features. A program that wants the host's is told the world's machine.
- Every `openat` that names no device looks at six bytes more of its path.

## Alternatives considered

- **Put the files in the image.** No sentry code, but the text would be fixed when the image is made: the processor count of the machine that made it, and no `btime` of the world. Rejected.
- **The host's own `/proc/cpuinfo` and times.** More detail, but the host shows through, against the machine definition, and macOS has no such files. Rejected.
- **A buffer for the whole text at each read.** Simpler, but 64 processors' `/proc/cpuinfo` is about 9 KiB on the sentry's stack, where a call's frame is kept under 9 KiB ([ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md)). Rejected.
- **Real processor times.** A world counts no time per processor; giving the host's would show the host. Rejected for now.
