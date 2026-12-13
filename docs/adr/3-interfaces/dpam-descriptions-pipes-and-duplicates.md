+++
id = "dpam"
title = "Open-file descriptions and pipes"
date = 2026-12-11
needs = ["3ybz", "rncn", "as6z", "p3p8", "srkc", "72jc"]
amends = ["as6z", "srkc", "72jc"]
supersedes = []

[[claims]]
id = "c1"
text = "Duplicates share the file offset and status flags, and a closed name leaves the others open"
check = "test crates/belljar-linux/tests/pipes.rs::duplicates_share_the_offset_and_the_status_flags"

[[claims]]
id = "c2"
text = "A layer file and a device can be duplicated"
check = "test crates/belljar-linux/tests/pipes.rs::a_layer_file_and_a_device_are_duplicated_too"

[[claims]]
id = "c3"
text = "dup3 answers its errors in Linux's order"
check = "test crates/belljar-linux/tests/pipes.rs::dup3_follows_linux"

[[claims]]
id = "c4"
text = "The standard streams close like any descriptor, the lowest free number is taken, and a write to a duplicate of a standard stream goes to the host as that stream's write"
check = "test crates/belljar-linux/tests/pipes.rs::the_standard_streams_close_and_take_another_file"

[[claims]]
id = "c5"
text = "A pipe carries bytes in order, its read end is a FIFO and not seekable, and a write with no reader is EPIPE"
check = "test crates/belljar-linux/tests/pipes.rs::a_pipe_carries_bytes_and_ends_as_linux_says"

[[claims]]
id = "c6"
text = "pipe2 accepts only its flags, and a pipe past the world's table is ENFILE"
check = "test crates/belljar-linux/tests/pipes.rs::pipe2_checks_its_flags_and_its_limits"

[[claims]]
id = "c7"
text = "An empty read waits, and a write wakes the waiter"
check = "test crates/belljar-linux/tests/pipes.rs::a_read_of_an_empty_pipe_waits_for_a_write"

[[claims]]
id = "c8"
text = "A blocking write waits for room and answers the whole count, in order"
check = "test crates/belljar-linux/tests/pipes.rs::a_blocking_write_waits_for_room_and_answers_every_byte"

[[claims]]
id = "c9"
text = "A small write is whole or waits"
check = "test crates/belljar-linux/tests/pipes.rs::a_small_write_is_whole_or_waits"

[[claims]]
id = "c10"
text = "A gathered write reaches a pipe in order"
check = "test crates/belljar-linux/tests/pipes.rs::a_gathered_write_reaches_a_pipe_in_order"

[[claims]]
id = "c11"
text = "ppoll reports a pipe's ends as they are"
check = "test crates/belljar-linux/tests/pipes.rs::poll_reports_a_pipe_as_it_is"

[[claims]]
id = "c12"
text = "Two threads pass bytes through a pipe, each waiting for the other"
check = "test crates/belljar-hvf/tests/pipes.rs::bytes_cross_a_pipe_between_two_threads_that_wait_for_each_other"

[[claims]]
id = "c13"
text = "A pipe takes the standard output and gives it back"
check = "test crates/belljar-hvf/tests/pipes.rs::a_pipe_in_one_thread_and_standard_output_pointed_at_it"
+++
# ADR dpam: Open-file descriptions and pipes

## Context

[ADR 72jc](72jc-execve-the-sentry-loads-a-program.md) is the first of four pieces of processes. This is the second: descriptors that share an open file, and pipes. `vfork`, `wait4` and `fork` need both, as a child shares its parent's open files and talks to it through pipes. A shell needs them alone too: `exec >file`, `cmd 2>&1` and `$(…)` in one process are `dup2` onto the standard streams and a pipe.

Facts checked on 2026-12-11:

- Each descriptor holds a copy of its open file (`Slot` in `belljar-linux/src/lib.rs`). A duplicate (`F_DUPFD`) copies it, so the two have their own offsets, where Linux's share one. A duplicate of a file of the layer or of a device is `ENOSYS`. `dup`, `dup3` and `pipe2` are not answered.
- Descriptors 0 to 2 are not slots. Each call that meets them has a case of its own, about a dozen in all: a write to 1 or 2 goes to the host, a read of 0 is the end of input, `close` answers 0 and keeps them, and `fstat` describes a pipe. A program cannot point 1 at a file.
- The host carries out a futex wait by reading the word through the program's tables (`program_word` in `belljar-hvf/src/mac.rs`), and refuses a word the program cannot reach. The sentry refuses a program's futex on any address outside the program's memory.
- The sentry block's words from `0x4010_6000` on are free: the clone frames end there (64 slots of 256 bytes from `0x4010_2000`), and the tables start at `0x4018_0000`.
- Linux, from `pipe(7)`, `dup(2)` and `pipe(2)`:
  - A pipe holds 64 KiB. A read of an empty pipe waits while a writer is open, and is 0 when none is. A write with no reader open is `SIGPIPE`, then `EPIPE`.
  - A blocking write of up to 4 KiB (`PIPE_BUF`) is written whole, at once. A larger one waits until every byte is written, so it never returns a short count. With `O_NONBLOCK`, an empty read and a write with no room are `EAGAIN`, and a large write may be short.
  - `pipe2` takes `O_CLOEXEC` and `O_NONBLOCK`. `dup3` takes `O_CLOEXEC` only, and the same descriptor twice is `EINVAL`. `dup2` of a descriptor onto itself returns it. `dup` gives the lowest free descriptor, the standard ones included.
  - The offset and the status flags (`O_APPEND`, `O_NONBLOCK`) are the description's, and close-on-exec is the descriptor's.
  - `F_GETPIPE_SZ` gives the size, and `FIONREAD` the bytes waiting, on either end.

## Decision

1. **A descriptor names a description; the description holds the open file.** The sentry keeps up to 64 descriptions, each with its open file and a count of the descriptors that name it. `dup`, `dup2` (as `dup3` with no flags, and the same descriptor answers itself), `dup3` and `F_DUPFD` add a name. `close` removes one, and the last closes the description. The offset, the status flags and a layer file's path are the description's, so duplicates share them, for every kind of open file. Close-on-exec stays the descriptor's ([ADR 72jc](72jc-execve-the-sentry-loads-a-program.md)).
2. **The standard streams are descriptions,** `Stream(0)`, `Stream(1)` and `Stream(2)`, named by descriptors 0 to 2 at the start.
   - A write to any descriptor naming `Stream(1)` or `Stream(2)` goes to the host with the stream's number, so the host and the ring ([ADR 3ybz](3ybz-the-ring-for-host-crossings.md)) see only 1 and 2. A read of `Stream(0)` is the end of input.
   - They close like any descriptor, and a new descriptor takes the lowest free number, 0 to 2 included. A program can then point 1 at a file or a pipe. This amends [ADR as6z](as6z-step-5b-a-dynamically-linked-program-runs.md), under which closing them answered 0 and kept them.
   - The cases for 0 to 2 become cases of `Stream`.
3. **`pipe2` makes a pipe of 64 KiB, the size Linux gives:** two descriptions, its read end and its write end. The flags are `O_CLOEXEC` and `O_NONBLOCK`, and any other is `EINVAL`.
   - The bytes are kept in the sentry's own memory, which the program cannot reach: one pool block, mapped for EL1 only at `0x3FE0_0000`, below the sentry's block, holding 31 pipes of 64 KiB. It is backed when the first pipe is made. A world has at most 31 pipes, which fill the block; a pipe lives while either end is open. Past that the answer is `ENFILE`, and `ENOMEM` when the pool cannot back the block.
   - A `writev` to a pipe takes up to 1,024 pieces (`UIO_MAXIOV`), as Linux does.
   - A read takes what is there, up to the count asked. A write follows `pipe(7)`: up to 4 KiB at once, whole; more, in pieces until every byte is written. With no reader open it is `EPIPE`, as no signal reaches a world yet.
   - `O_NONBLOCK` is a status flag, set by `pipe2` or `F_SETFL`, and gives Linux's `EAGAIN`.
   - `fstat` describes a pipe (`S_IFIFO`, mode 0600), `lseek` is `ESPIPE`, `F_GETPIPE_SZ` is 65,536, `F_SETPIPE_SZ` answers 65,536 for any size up to it and `EPERM` past it, and `FIONREAD` gives the bytes waiting.
4. **A call that must wait is carried out on the host, and asked again.**
   - Each pipe has a counter of its changes, a word at `0x4010_6000 + 4 × pipe` in the sentry's block. A read, a write or the close of an end adds one.
   - A call that must wait answers `Step::Block`: a wait on that word for the value the sentry saw. The caller lets go of the sentry, has the host wait, and then asks the same call again. The host wait reads the word from the sentry's block, which the program cannot write, and it wakes when the word has changed, so a change made in between is never missed.
   - A change wakes the waiters only when some exist: `Sentry::wake_due` gives the wake, which the caller carries out after the call, as it does with `release_due`.
   - A blocking write that waits partway keeps what it has written in its thread's record. Asked again, it goes on from there, and it answers the whole count once every byte is written.
5. **`ppoll` reports a pipe as it is,** without waiting for it. The read end is readable with bytes in the pipe, and hung up with no writer. The write end is writable with room, and in error with no reader. A `ppoll` that finds nothing ready behaves as it does now: it sleeps for its timeout. Waking on a pipe's change is part of the `poll` ADR that [ADR 7dp4](../8-process/7dp4-what-steps-5-and-6-still-need-after-threads.md) orders later.
6. **`execve` closes descriptors through the descriptions** ([ADR 72jc](72jc-execve-the-sentry-loads-a-program.md)), so a pipe's end closes, with its wake, when its last descriptor does.

### Results

Measured with ledgerbook, specs in `measurements/belljar/step-5f/` of the organisation repository, Apple M5 Pro, macOS 27.2, 10 runs per cell, ticks of the 24 MHz guest counter.

| What | Spec, batch | Before (`f0f8dff`) median, range | After median, range | Verdict |
|---|---|---|---|---|
| A pipe: 10,000 rounds of a 4 KiB write and read in one thread | `pipes.toml`, `20261211T000102-2634` | | 100,008.5 (97,785 to 107,353) | 0.42 us a round |
| A pipe: 10,000 round trips of one byte between two threads, each waiting on the host | `pipes.toml`, `20261211T000102-2634` | | 1,985,039.5 (1,829,158 to 2,103,640) | 8.3 us a round trip |
| 100,000 calls the sentry answers (`close` of a descriptor not open), release | `calls.toml`, `20261211T000109-cc44` | 53,781 (53,127 to 55,764) | 55,017 (54,690 to 55,805) | within the noise |
| The whole read of ws-100000, debug, [ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)'s gate of 480,000 | `walk.toml`, `20261211T000243-a42e` | 429,951.5 (425,737 to 435,253) | 453,801.5 (450,236 to 466,862) | 5.5 % slower; the gate is met |
| The same, release | `walk-release.toml`, `20261211T000308-944e` | 541,601.5 (506,011 to 580,957) | 590,399 (549,967 to 643,824) | within the noise |

- The open question, what a pipe costs, is answered: a write and a read of 4 KiB with no wait take 0.42 us together, and a handoff between two threads with a wait each way 8.3 us, which is the futex round trip of [ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md) (8.8 us): the host's wait is the cost.
- The walk costs about 0.24 ticks (10 ns) more per file in a debug build: `openat` and `close` now take a description too, in steps a debug build does not inline. Two changes that look at a slot's kind in place, without copying it, were tried and measured, and did not change it (batches `20261211T000211-43cf` and `20261211T000243-a42e`). In a release build the difference is within the noise. The gate is still met.

### Tests

- `belljar-linux/tests/pipes.rs`: duplicates share the offset and the status flags; a layer file and a device are duplicated; `dup3`'s checks in Linux's order; the standard streams close, a new descriptor takes 1, writes reach the file, and `dup2` back reaches the host; a pipe carries bytes, ends with no writer and is `EPIPE` with no reader; `pipe2`'s flags, its 31 pipes and `ENFILE`, and `ENOMEM` with no pipe memory; an empty read waits (`Step::Block`) and a write wakes it (`wake_due`), and the program cannot futex on the counter; a 100,000-byte blocking write waits for room and answers the whole count, in order; a small write is whole or waits, and `O_NONBLOCK`'s rules; a gathered write; `ppoll` of both ends.
- `belljar-linux/tests/properties.rs`: random calls, `dup`, `dup3` and `pipe2` among them, never panic.
- `belljar-hvf/src/layout.rs`: the pipes' counters lie in free words of the sentry's block, outside the program's memory.
- `belljar-hvf/tests/pipes.rs`, on the hypervisor: a pipe in one thread with standard output pointed at it and back; 1 MiB across a 64 KiB pipe between two threads that wait for each other; 1,000 round trips.
- Opt-in, `belljar-hvf/tests/dynamic.rs`: `bash -c` with `>&2`, `exec 3>&1 >/dev/null`, `>&3` and `exec 1>&3 3>&-` from the userland image.

## Consequences

- A program can point its standard streams at a file or a pipe, and duplicates share their offset as on Linux. `exec >file`, `2>&1` and a pipe within one process work.
- Any open file can be duplicated, a layer file and a device included.
- The host's wait reads one more kind of word, in a range of the sentry's block that the sentry alone writes.
- A world whose only thread waits on a pipe that it alone could write waits for ever, as on Linux, where no other process or signal could end it. A world with no other process cannot do so usefully; detecting it is left to the processes ADRs, when another process can.
- The pipes' block takes 2 MiB of the pool's address space, and costs only the pages written.
- `openat` and `close` cost about 10 ns more in a debug build (Results).

## Alternatives considered

- **Keep a copy in each descriptor, and copy changes to its duplicates.** Rejected: every change to an offset would search every descriptor, and a layer file's path would be stored twice.
- **Pipes in the program's memory.** Rejected: the program could read and change another end's bytes and the counter that governs the waits. The sentry's memory is the program's to reach through calls only (deny by default).
- **A buffer of 4 KiB per pipe in the sentry's block.** Rejected: 31 of them would take 124 KiB of the roughly 500 KiB free in the block, and a writer of more than 4 KiB would wait on every page, where Linux takes 64 KiB at once.
- **A counter the host keeps per pipe, changed by a call from the sentry.** Rejected: each change would cost a crossing, and a counter that the host keeps apart from the sentry's state needs a protocol to stay equal to it. A word in the sentry's block, read by the host, is a futex as it already is.
- **A blocking write answers the part that fits, as a short count.** Rejected: `pipe(7)` says it waits until every byte is written, and a program may rely on it.
