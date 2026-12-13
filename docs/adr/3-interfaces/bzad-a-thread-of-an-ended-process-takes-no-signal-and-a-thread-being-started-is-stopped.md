+++
id = "bzad"
title = "Threads of an ended process take no signal"
date = 2026-12-11
needs = ["pae9", "vaev", "aunw"]
amends = ["pae9", "vaev", "aunw"]
supersedes = []

[[claims]]
id = "c1"
text = "A thread of a process that a signal ended is given no signal"
check = "test crates/belljar-linux/tests/processes.rs::a_thread_of_a_process_a_signal_ended_has_no_signal_due"

[[claims]]
id = "c2"
text = "A process ended while one of its threads is being started is not reaped until that thread has been started and stopped"
check = "test crates/belljar-linux/tests/processes.rs::a_process_ended_while_its_thread_is_being_started_ends_when_that_thread_has_stopped"

[[claims]]
id = "c3"
text = "A thread the host cannot start in an ended process does not keep the process from ending"
check = "test crates/belljar-linux/tests/processes.rs::a_thread_the_host_cannot_start_in_an_ended_process_lets_the_process_end"

[[claims]]
id = "c4"
text = "A child with a running thread that ends by exit_group or by a kill from its parent leaves another process's memory as it was, while that process checks it"
check = "test crates/belljar-hvf/tests/fork.rs::a_process_that_ends_with_a_thread_running_ends_in_its_own_space_while_others_make_calls"
+++
# ADR bzad: Threads of an ended process take no signal

## Context

[ADR aunw](aunw-a-process-ends-after-its-threads-have-stopped.md) made a process end only after the host has stopped its threads. A test written to show it (a parent that forks a child, which starts a thread, and kills it with `SIGKILL`, 400 times, while another process checks its memory) ended the whole world with status 137 in the fourth round, with and without ADR af7k. The cargo gate's build of carboy also fails in about one run of ten (ADR aunw left it at 18 of 20); this ADR was looked for as its cause, and is not it (see Results).

Facts, from a trace of the host's joins, leaves and `exit_group` on 2026-12-11:

- The call that ended the world came from the thread of the killed child, not from PID 1: its host thread `slot 1` ran `exit_group(137)` after the child's other thread had stopped.
- `kill` makes the signal pending for the first thread of the target process and marks the process's threads as ending. The thread, in a call when it was killed, then finished the call; the sentry asked whether a signal was due for it, found `SIGKILL` pending, and delivered it. A thread of an ending process is not in the process the sentry has loaded, which is the caller's (PID 1), so the signal's default action ended PID 1 and so the world.
- Read from the code, not shown by a test that fails without it: a thread that `clone` has handed to the host is not running until the host's join. A `kill` of its process in that window marks its slot as ending and asks the host to stop the slots; the host stops only what runs, so the slot was freed, and the thread joined afterwards: a thread of a process that no longer existed, running in memory that had been given back.

## Decision

1. **A thread of a process that ended takes no signal.** `signal_due` is false for a thread whose process ended. The thread stops at the host's next stop, as ADR pae9 says it does.
2. **A slot handed to the host to start keeps its place until the host has started it, and the one who ended the process frees it.** The sentry marks the slot as starting when the call returns `Start` (under the lock, so no kill falls between). `free_slots` frees no starting slot and gives those slots back. The thread that ended the process waits for them (a sleep of 50 µs on the host, then it tries again) until the host has started the thread. When the host has started a thread, its starter asks whether the process ended meanwhile; if so the host stops the thread, and the starter does no more: the slot is not freed by the starter. When the host cannot start it, the slot is free and a process that waited for it ends.

   The slot is freed by one thread only because a slot freed at once is taken again by another process, and a second free from a stale list of slots would then end that process early, with a thread of it still running.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the spec `measurements/belljar/step-5s/carboy.toml`; the tests run under `cargo test`, which is not a ledgerbook measurement but a pass or fail count.

| Measure | Result | Batch |
|---|---|---|
| The witness and spin tests together, 40 runs each build | merged ADR aunw: witness fails every run (exit 137), spin 0 of 40 fail; decision 1 alone: both 0 of 40; decisions 1 and 2 with the starter freeing the slot: spin 7 of 40 fail; **final: both 0 of 40** | not in the ledger |
| carboy's cold build in a world, 20 runs, final build | **18 of 20 passed**, the same as ADR aunw (18 of 20); wall time median 1,940 ms | `20261211T065807-e6fa` |
| `fork bench 200` (200 forks and waits, ticks of 24 MHz), release, 20 runs each, interleaved, before (ADR aunw) and after, at 0 and 128 MiB touched | 0 MiB: before 510,589 (399,591 to 563,995), after 505,455 (411,784 to 557,222); 128 MiB: before 563,453 (487,710 to 609,524), after 561,360 (536,695 to 660,159): within the noise | `20261211T070337-6adc` |
| the same, decision 1 only | 17 of 20 passed | `20261211T065350-6650` |
| the same, with the starter freeing the slot | 20 of 20 passed, and the spin test failed 7 of 40 | `20261211T063014-af0a` |

The carboy rate does not separate these builds: 17, 18, 20 and 18 of 20 passes are the same rate within the spread of 20 runs. **The corruption of `rustc`'s command line is not fixed by this ADR**, and the defects here are not its cause; a cause is still to be found (ADR nefy).

### Tests

- `tests/processes.rs` of `belljar-linux`: a thread of a process a signal ended has no signal due (fails without decision 1); a process ended while its thread is being started keeps its slot until the host has started it, is not reaped before, and ends when the ender frees the slot, six rounds beside another process (decision 2); a thread the host cannot start in an ended process lets the process end.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c` `witness`: 400 rounds of a child with a running thread that ends by `exit_group` or by `SIGKILL` from its parent, while another process checks its memory all the time. It ended the world in the fourth round before (exit 137), and passes now.

Not verified: Windows behaviour (crosscheck only builds and lints); that the host-start window of decision 2 was ever hit by a real build (no test shows it ends a world without the decision: the witness needs decision 1 only); the cause of the corrupted command line.

## Consequences

- A signal sent to a process whose thread is in a call no longer ends PID 1 and so the world.
- A thread that was handed to the host as its process ended is stopped, and its slot and its process's memory are not freed under it.
- A `clone` costs one more lock after the host has started the thread, and a `kill` of a process with a thread being started waits for the host to start it, trying again every 50 µs (its cost was not measured: it needs a kill in that window). The fork and wait of 200 processes costs the same within the noise.
- A thread that is started and stopped at once runs for a moment before it stops, as it did before; it can make a call, and the call ends without an answer (ADR pae9).

## Alternatives considered

- **The starter frees the slot when it finds its process ended.** Tried first: the slot is then free while the ender still holds the list of slots it was told to free, and the ender's `free_slots` then cleared the wait of whichever process had taken the slot (the likely cause: the faults were zeroed code pages and read-only stacks of running processes, and they stopped when only the ender freed). The spin test failed 7 of 40 runs, against 0 of 40 without the change.
- **Have the host remember a stop for a slot it has not joined.** The host cannot tell a stop of this thread from one left by an earlier thread in the same slot; the sentry knows which.
- **Free the slot at once and refuse the join.** The host's join would have to ask the sentry, which it must not call.
- **Deliver the signal in the right process.** The thread is ending; delivering anything to it is work for nothing.
