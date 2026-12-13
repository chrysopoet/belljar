+++
id = "aunw"
title = "A process ends after its threads stop"
date = 2026-12-11
needs = ["pae9", "vaev", "gnmn"]
amends = ["pae9", "vaev"]
supersedes = []

[[claims]]
id = "c1"
text = "A process whose thread is still running is not reaped, and its parent's wait is answered only after the thread has stopped"
check = "test crates/belljar-linux/tests/processes.rs::a_process_with_threads_running_is_not_reaped_until_they_have_stopped"

[[claims]]
id = "c2"
text = "Children that end with a thread still running leave the memory of other processes as it was"
check = "test crates/belljar-hvf/tests/fork.rs::a_process_that_ends_with_a_thread_running_leaves_no_trace_in_the_memory_others_get"
+++
# ADR aunw: A process ends after its threads stop

## Context

The build gate ([ADR gnmn](gnmn-more-open-files-256-descriptors-and-descriptions.md)) has an intermittent failure: `rustc` panics in `getopts` ("this long-format option was given no name") in 2 of 10 builds of carboy, so the build ends 101. Something corrupts a process's memory.

Facts read from the code on 2026-12-11. A process that ends while another of its threads runs ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)) has `end_process` do, in one call under the sentry's lock: close its descriptors, **give its memory back** (`Heap::release_all`, whose blocks the next `fork` or `execve` is given), mark it ended and wake its parent. Only after the call does the sentry's caller let go of the lock and ask the host to stop the other threads' vCPUs, which a vCPU leaves only where it is safe to (in the program, or waiting on the host). Until then the thread keeps running its program, over blocks that are now another process's.

Test, on 2026-12-11: `fork.c`'s `stress 8 200 spin`, in which every odd child forks a grandchild that starts a thread writing one word forever and then ends, fails every run with a fault of the sentry itself (`GuestFault`, syndrome `0x5a000002`, address `0x4000_0200`, the sentry's vector table): the stopped-late thread wrote memory that a later process was given, and the sentry read it back.

## Decision

1. **A process that ends is `Ending` until its other threads have stopped.** `end_process` closes its descriptors, takes its parent's other children for PID 1, releases a `vfork` parent, and records the slots of its other threads. When there are none it ends at once as before. Otherwise it is neither reapable nor gone: `wait4` counts it as a child and waits, a signal does not reach it.
2. **The caller's stop ends it.** `Sentry::free_slots` frees the slots of the stopped threads and, for each `Ending` process that waited for them, gives its memory back, marks it `Ended` and wakes its parent, with `SIGCHLD`. The sentry's caller runs the wakes after `free_slots` as it does after any call, one function for both.
3. **The same for a process a signal ends** (`Step::Stop`), which has the same order.
4. **No new call, type or state on the interface.** `Step`, `ProcessExit` and `free_slots` keep their shape.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the spec `measurements/belljar/step-5r/carboy.toml`, a release build, a root copied from the container.

| Claim | Result |
|---|---|
| The spin stress fails before and passes after | before: a sentry fault, every run; after: `stress ok 8 200`, 14 of 14 fork tests pass |
| A parent's wait is not answered before the threads stopped | `tests/processes.rs`: `wait4` with `WNOHANG` is 0 and a wait blocks until `free_slots`, which wakes it |
| carboy's build in a world, 20 runs | 18 of 20 end 0 (batch `20261211T051217-1869`): the `getopts` panic is **not gone**; 1 more failure in 40 direct runs (the same panic) |

The change is not on a call's path (it runs when a process ends), so the walk gate of [ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) was not measured again.

Not verified: that this race is what corrupts `rustc`'s arguments. The failure rate went from 2 in 10 to 3 in 60, which 10 runs could not tell apart from a fall, so another cause remains and is the next iteration.

### Tests

- `tests/processes.rs` of `belljar-linux`: a process with a thread running is not reaped, and its parent's wait is not woken, until `free_slots`.
- `tests/fork.rs` of `belljar-hvf`, from `fork.c`: `stress 8 200 spin`, whose children end with a thread running.

## Consequences

- A thread that outlives its process's end can no longer write memory another process was given.
- A parent sees its child end a little later when the child had threads: after the host stopped them, which is every 5 ms at most.
- The sentry's caller must run the wakes after `free_slots`; a caller that does not leaves a parent waiting.

## Alternatives considered

- **Hold the lock across the stop.** A vCPU may wait for the lock inside the sentry, where it cannot be stopped, so the stop would wait for the lock the stopper holds.
- **Keep the memory until the parent reaps.** The parent can reap between the end and the stop, so the thread would still run.
- **Stop the threads before the call.** The host stops them only after the sentry has decided to end the process.
