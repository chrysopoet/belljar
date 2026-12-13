+++
id = "synu"
title = "A poll that waits: ppoll"
date = 2026-12-11
needs = ["srkc", "dpam", "vaev"]
amends = ["srkc", "dpam"]
supersedes = []

[[claims]]
id = "c1"
text = "A poll with nothing ready waits for a change of a pipe, and a write wakes it"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_with_nothing_ready_waits_for_a_change_of_a_pipe"

[[claims]]
id = "c2"
text = "A poll is woken by the close of the writer and reports the hang-up"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_is_woken_by_the_close_of_the_writer"

[[claims]]
id = "c3"
text = "A poll with a limit gives up at its time and keeps the time across wakes"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_gives_up_at_its_time_and_keeps_it_across_wakes"

[[claims]]
id = "c4"
text = "A poll that finds something ready forgets its time"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_that_finds_something_ready_forgets_its_time"

[[claims]]
id = "c5"
text = "A poll of no descriptors waits for its time or for none"
check = "test crates/belljar-linux/tests/threads.rs::ppoll_finds_every_descriptor_ready_and_waits_only_when_asked_for_nothing"

[[claims]]
id = "c6"
text = "A poll waits for a write and for a close, and gives up on time"
check = "test crates/belljar-hvf/tests/pipes.rs::a_poll_waits_for_a_write_and_for_a_close_and_gives_up_on_time"

[[claims]]
id = "c7"
text = "Round trips that wait in poll complete"
check = "test crates/belljar-hvf/tests/pipes.rs::round_trips_that_wait_in_poll_complete"
+++
# ADR synu: A poll that waits: ppoll

## Context

[ADR dyyp](../8-process/dyyp-what-steps-5-and-6-still-need-after-kept-vcpus.md) puts `poll`, `epoll`, `eventfd`, timers and `/proc` fourth. A defect shows first: `ppoll` with nothing ready does not wait for a pipe. [ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md) made it a sleep, for the limit or for ever, and [ADR dpam](dpam-descriptions-pipes-and-duplicates.md) made the pipes without making the poll wait on them. A thread that polls a pipe for input, with no limit, never wakes; with a limit it wakes only when the limit ends, whatever the writer did.

Facts, from `strace -f` of the toolchain's own `cargo build --release --offline` (not the `rustup` proxy that the image puts first on the `PATH`) in a Linux container on 2026-12-11, the `belljar-workloads` image of `measurements/belljar/workloads/`, 28,822 lines:

- `cargo` polls the two pipes of each `rustc` it runs, one for its standard output and one for its error, with `ppoll(…, 2, NULL, NULL, 0)`: no limit, and it takes the answer as the signal to read. 28 `ppoll` calls in the trace: 22 with no limit on two pipes, and 6 with a limit of zero on the three standard streams. A `ppoll` that never wakes stops the build at the first `rustc`.
- The same trace has no `epoll_create1`, `epoll_ctl`, `epoll_pwait` or `eventfd2`: those are `rustup`'s (a `tokio` runtime of the proxy) and a toolchain from a pack has no proxy. They are for the Node step.
- It also has the calls this ADR does not make: `socketpair` (a `SOCK_SEQPACKET` pair), `recvfrom`, `chdir`, `umask`, `linkat`, `fchown`, `getrusage` and a `readlinkat` of `/proc/self/exe`, for the next ADRs.

Facts read from the code on 2026-12-11:

- A call that waits for a pipe is `Step::Block`: the caller waits on the host, as for a futex, on the pipe's counter word, and asks the same call again. The word is the pipe's own, so a thread can wait on one pipe only.
- The sentry's `Block` ignores a limit: the host call is made with none.

## Decision

1. **One word for every poll.** A `poll` that finds nothing ready waits on a word of its own, the last of the wait words, which any change of any pipe moves: bytes written or read, an end closed. A change while no poll waits writes nothing and wakes nobody (one flag tested in `changed`). The word and its flag are the sentry's, as the pipes' counters are, and the program cannot wait or wake on it. The poll that wakes asks its call again and looks at the descriptors; a change that is not the one it waits for sends it back to wait. A pipe has no word to share, and one word for all pollers is spurious wakes for unrelated pipes; the cost is bounded by the changes of the pipes and is measured (Results).
2. **The limit.** A `poll` with a limit waits for it at most: the `Block` carries it to the host, as a futex wait does. The thread's give-up time, on the monotonic clock, is kept in the thread when the call first waits, and the call asked again waits for what is left, not for the whole limit again. At its time it answers 0 events. A limit of zero never waits. A call that is answered, whatever the answer, forgets the time. No limit waits until a change.
3. **A signal ends it.** A poll is a call that would wait: a signal due is `EINTR` before it waits, and one sent while it waits cuts it short ([ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) decisions 6 and 7). It is never restarted, and an `EINTR` forgets the time.
4. **Descriptors are read as before.** A pipe's end is ready as ADR dpam says; a standard input is hung up, a standard output writable, and a file or a folder always ready. A poll of no descriptor is a wait for the time given, which a change may wake and send back to wait.
5. **Not carried, and said so:** `ppoll`'s signal mask is not applied during the call; `poll`'s other forms, `pselect6` and `select`, stay `ENOSYS`; `epoll`, `eventfd`, `timerfd` and `signalfd` stay `ENOSYS` until the Node step; a descriptor that is a socket is not a pipe, as `socketpair` is the next ADR.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5k`, load average 4 to 6 from other work; the before is the merge of ADR vaev (`03b360b`), built in a worktree, and interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| 2,000 round trips of one byte between two threads over two pipes, the receiver waiting in `read`, release: the after build against the cell with `ppoll` before the `read` | `read` 472,577 ticks (330,763 to 479,215), 9.8 µs a trip; `ppoll` 476,560 (417,776 to 489,688), 9.9 µs: within the noise | `20261211T030520-6b89` |
| The same round trips and 2,000 writes and reads of 4 KiB in one thread, before and after, release | round trips 468,304 (333,507 to 495,871) against 471,263 (357,662 to 506,790); writes and reads 21,834 against 21,759: within the noise | `20261211T030445-0989` |
| The whole read of `ws-100000`, debug, 20 runs each | before 480,944 (478,540 to 489,852), after 480,057 (474,993 to 487,019): within the noise, and under the gate of 500,000 ([ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) decision 10) | `20261211T030538-ef3c` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug | each within the noise (`null_call` 60,845 after, 548 ticks less) | `20261211T030550-a6a6` |

A first run of `poll.toml` recorded 20 runs that did not pass (batch `20261211T030507-7e4e`): the spec named an observation that the other cell's program does not print. The program now prints the same key in both cases.

### Tests

- `tests/pipes.rs` of `belljar-linux`, 4 new tests: a poll with nothing ready is a `Block` on the poll word and a write wakes it once and moves the word; the close of the writer wakes it and it reports the hang-up; a poll with a limit waits for the limit, then for what is left after a wake, answers 0 at its time, and the next poll has its own; a poll that finds a pipe ready forgets its time, and a later poll with no limit does not inherit it. `tests/threads.rs`: a poll of nothing is a wait, for the time given or for none. `tests/signals.rs`: a poll cut short is `EINTR` and forgets its time.
- `tests/pipes.rs` of `belljar-hvf`, 2 new tests, from `pipes.c`: a `ppoll` with no limit waits 15 ms or more for a byte from a thread that sleeps 20 ms first, then for its close, and one with a limit of 30 ms and nothing to wait for answers 0 events after 25 ms and before 2 s; 1,000 round trips that wait in `ppoll`.

Not verified: a poll of many descriptors under load (the cost of a spurious wake, one per change of any pipe, is not measured with more than one poller); Windows behaviour (crosscheck only builds and lints).

## Consequences

- `cargo` can wait for the output of a `rustc` it started.
- A change of a pipe pays one flag test, and a wake only when a poll waits.
- Pollers wake on a change of any pipe, so a world with many pollers and busy unrelated pipes does extra work: a per-pipe list of waiters would remove it and is not built until a measurement asks for it.
- `epoll` and `eventfd` are not built here; with them a program that waits on a set of descriptors would use the same poll word, once sockets and event descriptors can change it.

## Alternatives considered

- **A wait word per polled descriptor.** A futex waits on one word; waiting on several needs the host to wait on a set, a new host call. One word that every change moves needs none.
- **Poll by sleeping in short steps and looking again.** Wastes the machine, and adds the step to every wake. Rejected.
- **Build `epoll` first.** The toolchain's `cargo` does not use it; only a proxy and Node do. It waits for the Node step.
