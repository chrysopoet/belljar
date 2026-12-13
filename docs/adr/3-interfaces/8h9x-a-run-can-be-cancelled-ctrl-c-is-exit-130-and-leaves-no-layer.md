+++
id = "8h9x"
title = "A run can be cancelled with Ctrl-C"
date = 2026-12-11
needs = ["rncn", "qsu9"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A cancel calls each watcher once, a second cancel does nothing, and a watcher added after a cancel is called at once"
check = "test crates/belljar/src/lib.rs::a_cancel_calls_each_watcher_once_and_a_watcher_after_it_at_once"

[[claims]]
id = "c2"
text = "A watcher whose watch is dropped is not called by a cancel"
check = "test crates/belljar/src/lib.rs::a_dropped_watch_is_not_called"

[[claims]]
id = "c3"
text = "A world keeps the cancel it was given and sees it cancelled"
check = "test crates/belljar/src/lib.rs::a_world_keeps_its_cancel_and_clones_are_equal"

[[claims]]
id = "c4"
text = "A cancel before a run ends it with the cancelled error and leaves no layer file, and a cancel during a spinning, sleeping or threaded program does the same"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claims]]
id = "c5"
text = "Ctrl-C during a run exits 130 with no result printed and leaves no layer file"
check = "test crates/belljar-cli/tests/cli.rs::ctrl_c_is_exit_130_and_leaves_no_layer"

[[claims]]
id = "c6"
text = "Cancelled maps to the code cancelled with exit 130, and every code is listed in the schema"
check = "test crates/belljar-cli/src/main.rs::the_codes_of_the_table_are_the_schemas_list"
+++
# ADR 8h9x: A run can be cancelled with Ctrl-C

## Context

The command-line rules say that an interruption is clean, so Ctrl-C leaves no half-written data, and that exit 130 means interrupted. belljar had no signal handling: Ctrl-C ended the command by the signal, so the exit was not 130, and the layer file a run makes before its program starts ([ADR rncn](../4-data/rncn-step-4c-a-world-writes-a-layer-and-spills.md)) stayed behind, half written. [ADR qsu9](qsu9-the-commands-exit-codes-its-layer-and-its-groups-of-tests.md) left this open, and the deferred ADR cakk listed it first, with a dependency to choose.

A library caller had the same gap in another form. Once a run started, nothing outside it could end it, so a program that never ends held its caller forever. A caller that wants a time limit, and the command that wants Ctrl-C, need the same thing: a way to end a run from outside it. By the rule that logic another caller needs lives in a library, that way belongs to the core, and the command only turns a signal into it.

What the platform already had, read on 2026-12-11: a run that fails removes its layer file (`HvfPlatform::run`); a world that ends by a fault calls `Crew::finish` with the error, which wakes every wait and sleep and gives the vCPUs that run, and `hv_vcpus_exit` stops those; each vCPU loop checks `Crew::ending` before it enters the guest again.

## Decision

1. **The core has a `Cancel` handle.** `Cancel::new()`, `cancel()`, `is_cancelled()`, and `watch(f)`. Clones share one state, which is cancelled once and stays so. `watch` calls `f` on a cancel, or at once if the handle is already cancelled, until the returned `Watch` is dropped. Raising and registering take one lock, so a cancel either finds the watcher or has set the flag before the watcher looks. A world takes one with `World::cancelled_by(&cancel)`.
2. **A cancelled run is `Error::Cancelled`, and leaves no layer file.** It is a failed run, so ADR rncn's rule applies as it stands.
3. **The platform watches from the first vCPU's start to the world's end.** A cancel ends the world as a fault does: `Crew::finish(Err(Cancelled))` and `hv_vcpus_exit` of every vCPU that runs. A cancel before the run is `Cancelled` before anything is made. Nothing on a call's path changes: the watch is registered once for each world.
4. **The command cancels on the first `SIGINT`, and maps `Cancelled` to the code `cancelled` and exit 130.** The handler only writes one byte to a pipe, because a signal handler may only call what is async-signal-safe, and `cancel` takes a lock. A thread blocked on the pipe reads the byte and cancels. The handler is installed with `SA_RESETHAND`, so a second Ctrl-C ends the command at once, as by default. That is the way out if a world ever fails to stop, and it may leave the layer file.
5. **The dependency is `libc`, for Unix only, with default features off.** `sigaction`, `sigemptyset`, `pipe` and `write` have structures and constants that differ between macOS and Linux (`struct sigaction` has another layout on each). `libc` keeps them right on each system, where declarations written by hand would be a second copy to keep right. Either way the calls are `unsafe`. On Windows no run is made (`NoPlatform`), so the command installs no handler there.
6. **The name is "cancel", not "interrupt".** The platform already uses "interrupt" for a signal that cuts a guest's wait short (`Crew::interrupt`, [ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)), and a term has one meaning. The command's help still says that exit 130 is "interrupted by Ctrl-C", as the rules name that exit.

### What another caller does

A caller makes a `Cancel`, gives it to the world, and cancels it from any thread: at a time limit, on its own signal, or on a user's request. The consumer crate's test `a_caller_ends_a_run_at_its_own_time_limit` does so, with the library crates only.

### Verification

| Claim | Test | Result |
|---|---|---|
| A cancel calls each watcher once; a second does nothing; a watcher added after it is called at once; a dropped watch is not called | `belljar` unit tests (`a_cancel_calls_each_watcher_once…`, `a_dropped_watch_is_not_called`) | pass |
| A cancel before a run ends it with `Cancelled` and leaves no layer file | `check_platform_contract` (`check_cancels`), on the hypervisor by `tests/hypervisor.rs` | pass |
| A cancel during a run ends it, whether the program spins in the guest with no call, sleeps in `nanosleep` on the host, or spins on two threads while the first sleeps, and leaves no layer file | the same, with `forever spin`, `sleep` and `threads` | pass |
| The platform runs the next world after a cancel | the same: `exit_status` gives 42 after | pass |
| The test would catch a platform that does not stop: without the watch the contract hangs | the contract with the watch replaced by one that does nothing, run on 2026-12-11 | hung, as it should, and was stopped after 25 s |
| No race shows in the stop | the contract run 200 times in a row | 200 passes |
| Ctrl-C during a run is exit 130 with the code `cancelled` (or one `belljar: ` line without `--json`), prints no result, and leaves no layer file | `ctrl_c_is_exit_130_and_leaves_no_layer` (sends `SIGINT` once the layer file is there), with `--json` on `spin` and without on `threads` | pass, 20 runs in 20 |
| A caller of the libraries ends a run at its own limit | `a_caller_ends_a_run_at_its_own_time_limit` | pass |
| `cancelled` is in the table, `CODES` and the schema, with exit 130 | `the_codes_of_the_table_are_the_schemas_list`, `the_schema_is_the_reviewed_snapshot` | pass |
| What the command ships: `libc` adds no crate on macOS (already there through carboy's hash), one on Linux (5 to 6), none on Windows | `cargo tree -p belljar-cli -e normal --target …`, before and after | 17 → 17, 5 → 6, 5 → 5 |

### Not verified

- A cancel that lands in the instant between a vCPU's check of `Crew::ending` and its next entry into the guest. Hypervisor.framework's documentation does not say whether `hv_vcpus_exit` of a vCPU that is not in the guest is kept for its next entry. A world that ends by `exit_group` from another thread has the same window today. The 200 runs did not hit it, and a second Ctrl-C ends the command if it ever does.
- Linux and Windows behaviour: the handler builds and passes lint on Linux and the Windows build, but no run is made there.
- The cost of a world's start with a cancel: one lock and one allocation to register the watch, not measured. A call's path is unchanged (`serve` is not touched), so the per-call specs of steps 5k to 5q are not affected.
- Ctrl-C before the handler is installed, while the command reads the program file: it ends the command by default, before any layer file exists.

## Consequences

- An interrupted command exits 130 and leaves no partial layer. A script sees a new code, `cancelled`, with an exit it did not get before: breaking, and named so in the commit.
- A library caller can bound a run's time, which it could not before.
- The command has its first `unsafe` code, in one module of about 40 lines, and its first external dependency outside the product's crates and carboy, on Unix.

## Alternatives considered

- **Declare the system calls by hand,** as `belljar-hvf` does for `mmap` and the hypervisor. No dependency, but `struct sigaction` differs between macOS and Linux, so the declarations would be per system and checked only by a run. Rejected.
- **A signal crate (`ctrlc`, `signal-hook`).** Each wraps the same calls in more code than the four used here, and adds crates to what ships on macOS, where `libc` adds none. Rejected.
- **Remove the layer file in the handler and `_exit(130)`.** No library change, but the rule that a cancelled run leaves no file would sit in the command, where another caller cannot reach it. A signal that arrived during the refusal of an existing layer path would also delete a file the run never made. Rejected.
- **A cancel the platform polls.** No watcher, but a thread that wakes every few milliseconds for each world, or a check on a call's path. Rejected for the watcher, which costs nothing until a cancel.
- **A time limit as a `World` setting.** One use of a cancel built in. A caller makes it with a thread and a cancel, as the consumer test does, so a setting would be a second way to do one job. Rejected.
