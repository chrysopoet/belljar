+++
id = "he3x"
title = "pselect6, a wait for sets of descriptors"
date = 2026-12-12
needs = ["dpam", "vaev", "synu", "se77", "ta8g", "t52h", "dpzs"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "pselect6 refuses a negative count, a time of a billion nanoseconds or more, and sets or times the program cannot read, and a named descriptor that is not open is EBADF"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_refuses_what_linux_refuses"

[[claims]]
id = "c2"
text = "pselect6 reports each set as poll does, writes back only the ready descriptors, and reports no descriptor as an exception"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_reports_each_set_as_poll_does_and_writes_it_back"

[[claims]]
id = "c3"
text = "A pselect6 with nothing ready keeps its sets while it waits and writes back the time left when a byte arrives"
check = "test crates/belljar-linux/tests/pipes.rs::a_select_waits_keeps_its_sets_and_gives_back_the_time_left"

[[claims]]
id = "c4"
text = "A poll writes back the time left when it returns, as pselect6 does"
check = "test crates/belljar-linux/tests/pipes.rs::a_poll_gives_back_the_time_left_too"

[[claims]]
id = "c5"
text = "A poll cut short by a signal ends with EINTR and forgets its time"
check = "test crates/belljar-linux/tests/signals.rs::a_poll_cut_short_by_a_signal_is_eintr_and_forgets_its_time"

[[claims]]
id = "c6"
text = "A pselect6 whose signal-mask pair has a size other than 8 is refused with EINVAL"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_mask_is_checked_and_given_back_when_the_call_returns_with_no_signal"

[[claims]]
id = "c7"
text = "A pselect6 on a pipe waits for a writer and returns with its set and time as Linux gives them"
check = "test crates/belljar-hvf/tests/pipes.rs::a_select_waits_with_its_mask_and_gives_its_sets_and_time_back"
+++
# ADR he3x: pselect6, a wait for sets of descriptors

## Context

arm64 Linux has no `select` call. A C library builds `select` and `pselect` on `pselect6` (call 72), and [ADR synu](synu-a-poll-that-waits-for-a-pipe.md) left it unanswered (decision 5). In a world, call 72 ends the run as an unknown call.

Facts, checked on 2026-12-12:

- **bash waits in it.** bash 5.3, from the Node root that the organisation's `measurements/belljar/step-6h/make-root.sh` builds, runs `read -t 0.1` as a `pselect6`. In a world, `sleep 1 | { read -t 0.1 x; }` ends with "the program made system call 72, which belljar does not answer".
- **Linux's answer** (`fs/select.c`). `nfds` is an `int`: below 0 it is `EINVAL`, and past the process's table it is read as the table. The time is read first, then each set that is not null, as many bytes as `nfds` bits need, in whole 64-bit words. A descriptor named in a set and not open is `EBADF`. A set is read ready for `POLLIN`, a hang-up or an error, written ready for `POLLOUT` or an error, and an exception for `POLLPRI`. The answer is the number of bits set across the three sets. The sets are written back only with an answer of 0 or more. An `EINTR` leaves them as the program gave them.
- **The sixth argument** points at a pair, `{ const sigset_t *ss; size_t ss_len; }`. A null pointer, or a null `ss`, leaves the mask alone.
- **Linux writes the time left into the limit** when `pselect6` or `ppoll` returns, whatever the answer. A write that fails is ignored. glibc's `ppoll` and `pselect` hand the kernel a copy of the limit for that reason. glibc's `select` turns the time left back into the caller's `timeval`, as `select(2)` says Linux does.

## Decision

1. **`pselect6` is answered,** as `ppoll` is ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)). It reads the time first, then the three sets, up to `nfds` bits each and at most `FDS` (1,024, [ADR dpzs](dpzs-1024-descriptions-in-the-table-apart-from-the-sentry.md)). A descriptor in a set is read by `poll_events`, as `ppoll` and epoll read it ([ADR ta8g](ta8g-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md)). It is read ready for `POLLIN`, a hang-up or an error, and written ready for `POLLOUT` or an error. Nothing in a world is ever an exception: no descriptor gives `POLLPRI`, on Linux either for a pipe, a socket pair or a file.
2. **Linux's refusals:** a negative `nfds` is `EINVAL`, and `nfds` is truncated to an `int` as every such argument is ([ADR se77](../6-quality/se77-what-real-programs-found-signal-returns-device-reads-int-arguments-and-copies.md)). A time with 10⁹ nanoseconds or more is `EINVAL`. A set, a time or a pair the program cannot read is `EFAULT`. A descriptor named and not open is `EBADF`, and leaves the sets as they were.
3. **Its wait is `ppoll`'s.** With nothing ready, it waits on the poll word until its limit, which it keeps across the wakes ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)). A signal ends the wait as `EINTR` ([ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)). The sets are written back only with the answer, so a call asked again after a wake reads what the program asked.
4. **Its mask comes from the pair** and is used as `ppoll`'s is ([ADR t52h](t52h-a-call-that-waits-with-a-signal-mask-of-its-own.md)). A null pair or a null mask changes nothing, and a size other than 8 is `EINVAL`.
5. **`pselect6` and `ppoll` write the time left into their limit** when they return, whatever the answer, as Linux does. A limit the program cannot write is left as it is. Before this, `ppoll` left its limit unchanged.

### Results

Measured with ledgerbook on 2026-12-12, on the Apple M5 Pro, release commands, interleaved, 10 runs each, load average about 4.8 (the organisation's `measurements/belljar/step-6s`). The before is ADR gccq's commit, `d7c2b3d`. Ticks of 24 MHz:

| Measure | Result | Batch |
|---|---|---|
| 2,000 round trips of one byte between two threads over two pipes, each waiting before it reads | in `pselect6` 391,364 (309,923 to 409,785), 8.2 µs a trip; in `ppoll` 403,512 (344,123 to 425,073): within the noise. `ppoll` before: 381,046 (303,058 to 457,514), within the noise | `20261212T005200-b591` |
| `null_call`, `open_close_in_folder`, `read_and_seek`, `fstat`, 100,000 each, before and after | 72,550 / 71,539; 260,353 / 257,432; 158,100 / 158,655; 90,216 / 90,442: each within the noise | `20261212T005212-fd86` |

- **A wait in `pselect6` costs what a wait in `ppoll` costs.**
- **Nothing else moved:** the calls and `ppoll` without a limit are within the noise of the before.
- **bash's `read -t` runs in a world.** It was checked by hand on the Node root, and gives what Docker gives on the same root: 142 when the time runs out, and otherwise the line. Docker's root has no `/dev/null`, so `read -t 0 < /dev/null` was compared with nothing.

### Tests

- `belljar-linux`, `tests/pipes.rs`, 4 new tests:
  - Each set is reported as `poll` reports it and written back. A descriptor past `nfds` is not looked at, and nothing is an exception.
  - The refusals.
  - A wait on the poll word keeps its sets, and gives back the time left after a wake.
  - `ppoll` gives back no time left at its limit.
  - The existing test of a poll's limit now gives the limit again, as a program must on Linux.
- `tests/signals.rs`: `pselect6`'s mask is given back, a size of 7 is `EINVAL`, and an unreadable pair is `EFAULT`.
- `tests/properties.rs`: `pselect6` among the random calls.
- `belljar-hvf`, `tests/pipes.rs`, 2 new tests:
  - A `pselect6` with `SIGUSR1` in its mask waits for a thread's write, then for its close.
  - A limit with nothing to wait for answers 0 after 25 ms or more, with the set emptied and no time left. A byte waiting answers at once, with nearly all of 5 s left.
  - 1,000 round trips wait in `pselect6`.

Not verified:
- Linux's and Windows' behaviour on their own machines. crosscheck passes on Linux and on Windows under Wine. The first Wine runs failed in Rosetta ("invalid gdt selector index 5") until Docker Desktop was restarted on 2026-12-12; the rerun passed.
- GNU make's jobserver, which waits in `pselect`: the roots at hand hold no make.

## Consequences

- bash's `read -t`, `select` in a C program, and the tools built on them, such as make's jobserver and a timed read in a script, run in a world.
- A program that reuses its `ppoll` limit after a wait finds the time left in it, as on Linux. glibc's wrappers hand the kernel a copy, so a program built on them sees no change.
- **Breaking:** none for a program. `ppoll`'s limit is now written, as Linux writes it.

## Alternatives considered

- **Answer `pselect6` with `ENOSYS`.** bash's `read -t` then fails with an error rather than waiting. Rejected: a script that reads with a time limit would break.
- **Leave the limit unwritten,** as `ppoll` did. glibc's `select` would then report the whole time as left after a wait, which differs from Linux. Rejected: the same behaviour as Linux costs one write.
- **A set larger than 1,024.** A process has 1,024 descriptors, so a larger `nfds` names none it could have open. Linux reads it as its table too. Rejected.
