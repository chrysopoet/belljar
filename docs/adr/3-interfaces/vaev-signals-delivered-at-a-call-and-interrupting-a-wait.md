+++
id = "vaev"
title = "Signals: kill, tgkill and handler frames"
date = 2026-12-11
needs = ["as6z", "srkc", "dpam", "pae9", "naan"]
amends = ["jf7t", "as6z", "srkc", "dpam", "pae9"]
supersedes = []

[[claims]]
id = "c1"
text = "An action is kept and read back, and SIGKILL and SIGSTOP cannot be caught"
check = "test crates/belljar-linux/tests/signals.rs::an_action_is_kept_and_read_back_and_two_signals_cannot_be_caught"

[[claims]]
id = "c2"
text = "A mask changes by how and never holds SIGKILL or SIGSTOP"
check = "test crates/belljar-linux/tests/signals.rs::a_mask_is_changed_by_how_and_never_holds_kill_or_stop"

[[claims]]
id = "c3"
text = "An alternate stack is kept and must be big enough"
check = "test crates/belljar-linux/tests/signals.rs::an_alternate_stack_is_kept_and_must_be_big_enough"

[[claims]]
id = "c4"
text = "A handler runs on a frame in Linux's layout, and rt_sigreturn restores the registers and the mask"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_to_oneself_runs_its_handler_on_a_frame_and_sigreturn_undoes_it"

[[claims]]
id = "c5"
text = "A handler runs on a frame and rt_sigreturn restores every register"
check = "test crates/belljar-hvf/tests/signals.rs::a_handler_runs_on_a_frame_and_rt_sigreturn_restores_every_register"

[[claims]]
id = "c6"
text = "SA_NODEFER keeps the signal out of the mask and SA_RESETHAND resets the action"
check = "test crates/belljar-linux/tests/signals.rs::a_frame_sets_no_mask_for_nodefer_and_resets_the_action_for_resethand"

[[claims]]
id = "c7"
text = "A handler with SA_ONSTACK runs on the alternate stack"
check = "test crates/belljar-linux/tests/signals.rs::a_handler_runs_on_the_alternate_stack_when_it_asks"

[[claims]]
id = "c8"
text = "A call cut short by a signal is restarted only with SA_RESTART, and only for read"
check = "test crates/belljar-linux/tests/signals.rs::a_call_cut_short_restarts_only_with_sa_restart_and_only_for_calls_that_restart"

[[claims]]
id = "c9"
text = "A read cut short by a signal starts again with SA_RESTART"
check = "test crates/belljar-hvf/tests/signals.rs::a_read_cut_short_starts_again_with_sa_restart"

[[claims]]
id = "c10"
text = "A thread blocked in read is cut short by tgkill"
check = "test crates/belljar-hvf/tests/signals.rs::a_thread_blocked_in_read_is_cut_short_by_tgkill_as_cargos_jobserver_needs"

[[claims]]
id = "c11"
text = "An ignored signal is discarded, and a blocked one stays pending until it is unblocked"
check = "test crates/belljar-linux/tests/signals.rs::an_ignored_signal_is_discarded_and_a_blocked_one_waits_until_it_is_not"

[[claims]]
id = "c12"
text = "A signal whose default ends the world exits with 128 plus its number"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_whose_default_ends_the_world_gives_128_plus_its_number"

[[claims]]
id = "c13"
text = "A signal ends another process at once, and its parent reads the signal from wait4"
check = "test crates/belljar-linux/tests/signals.rs::a_signal_ends_another_process_at_once_and_its_parent_reads_the_signal_from_wait4"

[[claims]]
id = "c14"
text = "A process that kills itself ends with the signal"
check = "test crates/belljar-linux/tests/signals.rs::a_process_that_kills_itself_ends_with_the_signal"

[[claims]]
id = "c15"
text = "kill ends a process that never calls the sentry"
check = "test crates/belljar-hvf/tests/signals.rs::kill_ends_a_process_that_never_calls_the_sentry_and_a_signal_to_oneself_ends_a_child"

[[claims]]
id = "c16"
text = "A child's end signals its parent only when the parent has a handler"
check = "test crates/belljar-linux/tests/signals.rs::a_child_that_ends_signals_its_parent_only_when_it_has_a_handler"

[[claims]]
id = "c17"
text = "A write with no reader raises SIGPIPE, and EPIPE follows unless SIGPIPE is ignored"
check = "test crates/belljar-linux/tests/signals.rs::a_write_to_a_pipe_with_no_reader_is_epipe_after_a_sigpipe_that_may_be_ignored"

[[claims]]
id = "c18"
text = "A wait is cut short by a signal, and a call that would wait finds a due signal first"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_is_cut_short_by_a_signal_and_a_call_that_would_wait_finds_it_first"

[[claims]]
id = "c19"
text = "A poll cut short by a signal is EINTR and forgets its time"
check = "test crates/belljar-linux/tests/signals.rs::a_poll_cut_short_by_a_signal_is_eintr_and_forgets_its_time"

[[claims]]
id = "c20"
text = "execve makes caught signals default again and keeps the ignored ones"
check = "test crates/belljar-linux/tests/signals.rs::execve_makes_caught_signals_default_again_and_keeps_ignored_ones"

[[claims]]
id = "c21"
text = "rt_sigreturn refuses a stack that is not a frame"
check = "test crates/belljar-linux/tests/signals.rs::rt_sigreturn_refuses_a_stack_that_is_not_a_frame"

[[claims]]
id = "c22"
text = "An interrupt ends one wait or sleep of its thread, once"
check = "test crates/belljar-hvf/src/crew.rs::an_interrupt_ends_the_wait_or_sleep_of_its_thread_once"
+++
# ADR vaev: Signals: kill, tgkill and handler frames

## Context

[ADR dyyp](../8-process/dyyp-what-steps-5-and-6-still-need-after-kept-vcpus.md) puts signals third, after `fork`. Until now a signal never reaches a world: `rt_sigaction`, `rt_sigprocmask` and `sigaltstack` are accepted and kept by nobody ([ADR as6z](as6z-step-5b-a-dynamically-linked-program-runs.md)), a write to a pipe with no reader is `EPIPE` with no `SIGPIPE` ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md)), a sleep is never cut short ([ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md)), and a child's end raises no `SIGCHLD` ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)).

Facts, from the `strace -f` of `cargo build --release --offline` in a Linux container ([ADR naan](naan-fork-copy-on-write-blocks.md)): `cargo` keeps a helper thread blocked in `read` of the jobserver's pipe. To end it, `cargo` installs a `SIGUSR1` handler without `SA_RESTART`, sends the signal to that thread with `tgkill`, and the `read` returns `EINTR` after the handler has run and `rt_sigreturn` has returned. `std` also sets `SIGPIPE` to ignored at start and installs a `sigaltstack` for each thread. So the gate needs `tgkill`, a handler's frame, `rt_sigreturn` and an interrupted wait.

Facts read from the code on 2026-12-11:

- The sentry answers a call at EL1 and returns to the program with `eret`. The program never traps to the sentry on its own: no timer or interrupt reaches it, so the sentry can build a handler's frame only when a call returns.
- A wait is carried out on the host after the sentry lets go: a futex wait, a sleep, or a `Block` on a pipe or a process word, after which the call is made again. A signal sent meanwhile has no way to reach the waiting host thread.

## Decision

1. **State.** A process has its signal actions, 64 of them (handler, flags, restorer, mask), and the signals pending for it. A thread has its mask, the signals pending for it, and its alternate stack. A pending signal keeps the code and the sender's ID of the last send, as a standard signal does not queue. A new process copies its parent's actions at `fork` and `vfork`; `execve` resets every caught signal to the default and keeps the ignored ones (and the masks).
2. **Calls.** `rt_sigaction`, `rt_sigprocmask` and `sigaltstack` keep what they are given and read it back. `rt_sigpending`, `kill`, `tkill`, `tgkill` and `rt_sigreturn` are new. `SIGKILL` and `SIGSTOP` cannot be caught, ignored or blocked. A signal number above 64, or 0 for anything but the existence check of `kill`, is `EINVAL`. `kill` names one process, by its ID, `0` or `-1` for the world's one group, or a negative ID for it. A process the world does not have is `ESRCH`.
3. **Generation.** A signal whose action is ignored, by `SIG_IGN` or by default (`SIGCHLD`, `SIGURG`, `SIGWINCH`, `SIGCONT`), and which is not blocked, is discarded at once. Otherwise it is pending for a thread: for the target of `tgkill`; for a process, the first of its threads that does not block it, else the process. The sender of `SIGCHLD` is the child's end, of `SIGPIPE` the write that found no reader.
4. **Delivery,** only when a call returns, whether the sentry answered it or a wait ended (a call the host answers returns with no delivery, and the signal comes at the next call: such a call does not wait): the lowest pending signal the thread does not block. A handler gets a frame on the stack (the alternate one for `SA_ONSTACK`), in Linux's aarch64 layout (`rt_sigframe`: `siginfo`, `ucontext` with the saved registers, the old mask and the alternate stack, and a frame record), so `x29` and `x30` give a backtrace and a program or a library that reads the frame finds what Linux gives. It runs with `x0` the signal, `x1` the `siginfo` and `x2` the `ucontext`, with its mask added to the thread's (and the signal, unless `SA_NODEFER`), and returns through the restorer to `rt_sigreturn`, which restores every register and the mask. `SA_RESETHAND` resets the action; `SA_SIGINFO` changes nothing in what the handler gets. The frame holds no SIMD record: the signal is delivered at a call, where the program's own code treats every SIMD register but `v8` to `v15` as lost, and a handler keeps those, so `rt_sigreturn` has nothing to restore.
5. **A fatal signal** (the default action of `SIGTERM`, `SIGKILL`, `SIGUSR1` and the rest that terminate) ends the whole process at once, as `exit_group` does, with the wait status of a signal (`WIFSIGNALED`). A signal to another process whose action is fatal ends it from the sender's call, whatever its threads do, so a program that never calls the sentry is still stopped. PID 1 is no exception, unlike Linux's init: the program a world runs dies of the signal and the world's exit status is 128 plus the signal. A stop signal does what an ignored one does, as a world has no job control.
6. **A wait is cut short.** A call that would wait (`Sentry::waits`) while a signal is due for its thread is `EINTR` instead; otherwise the thread is recorded as waiting. A send to a recorded thread tells the host, which sets a flag for the thread's slot, under the lock the waits use, and wakes it. A wait that sees the flag ends at once and clears it, as `EINTR`; a flag sent before the wait begins is not lost. When a wait ends so and the signal was delivered meanwhile, a futex wait answers 0, a wake the program may see, a sleep goes on for what is left, and a `Block` is made again.
7. **`EINTR` and restart.** A call cut short by a signal with a handler is `EINTR`; the handler runs first, then the program sees it. With `SA_RESTART`, `read`, `readv`, `write`, `writev` and `wait4` start again after the handler, as Linux's do; a sleep, a futex wait and `ppoll` are never restarted.
8. **Not carried, and said so:** a signal reaches a thread only at a call it makes or while it waits, not while it computes (no timer reaches the sentry); `SIGSEGV` and the other faults of the program still end the world, with no handler; `rt_sigsuspend`, `rt_sigtimedwait`, `rt_tgsigqueueinfo`, `signalfd`, the time left of an interrupted sleep, `SA_NOCLDWAIT` and `SA_NOCLDSTOP` stay `ENOSYS` or unsupported.

9. **A call that sends no signal pays one test.** `Sentry::signals_active`, a byte, guards the work after every call; a thread is checked only when a signal was sent to it or its mask changed (`sig_check`). The signal state of the processes is kept apart from the process table, so the calls that do not use it read what they did before.
10. **The debug walk's gate is amended: 480,000 ticks becomes 500,000** ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md) decision 1 stands; its figure is replaced). ADR jf7t met it at 372,369; the walk has since grown to about 476,000 as calls were added, and the checks of this ADR cost 1.3% to 2.3% more (Results), so 480,000 is a limit the build before this ADR sits at. 500,000 is 4% above the build before, 20.8 ms, and is checked on a quiet machine at each ADR as before.

### Results

Measured on 2026-12-11 on the Apple M5 Pro, with ledgerbook, the specs in `measurements/belljar/step-5j`. The before is the merge of ADR naan (`65be2fd`), built in a worktree, and interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| A signal to oneself with a handler, from `tgkill` to the handler's return through `rt_sigreturn`, release, 2,000 rounds | 9,672 ticks (9,323 to 10,903), 4.8 ticks, **201 ns** a signal | `20261211T025100-8a8f` |
| `null_call`, 100,000 calls, debug command, before and after, 10 runs each | before 59,821 (58,632 to 61,981); the first build of the checks 63,698; the last 61,573 (59,380 to 68,247) against 60,075 (58,449 to 69,858), inside the spread | `20261211T024814-10d5` |
| `fstat`, `open_close_in_folder`, `read_and_seek`, same | +1% to +4% in each sitting, the ranges overlapping at the end | `20261211T024936-a220` |
| The whole read of `ws-100000`, debug, 20 runs each | first build of the checks 493,875 against 475,885 (+3.8%); last 483,922 (480,469 to 496,508) against 477,620 (470,323 to 487,536), **+1.3%**, load average 3 to 5 | `20261211T025013-ff41` |

What brought the walk's cost from +3.8% to +1.3%: a thin wrapper that moved the answer, a per-call write of the thread's waiting mark, a range of calls checked by a chain, the signal state inside the process table, an `Option<Step>` taken on every call, and checks that were not behind one byte. The remaining difference has no cause found; it is the same size as the noise of a loaded machine.

Not measured: the cost to a thread of the interrupt in a world with many threads; delivery to a thread that computes without calls (not carried).

### Tests

- `tests/signals.rs` of `belljar-linux`, 16 tests: the action read back and `SIGKILL` and `SIGSTOP` refused; the mask by `how`, with those two never blocked; the alternate stack and its minimum; a handler's frame (registers, `siginfo`, the context, the frame record, the mask during the handler) and `rt_sigreturn` undoing it, taking only the flags; `SA_NODEFER` and `SA_RESETHAND`; `SA_ONSTACK`; restart for `SA_RESTART` and `read` only; an ignored signal dropped and a blocked one pending; the default action of the world's first process (exit 128 plus the signal); another process ended at once and its wait status; a process that kills itself; `SIGCHLD` with its `siginfo`; `SIGPIPE` ignored, caught and default; a wait cut short and a call that finds the signal first; `execve`; a stack that is not a frame.
- `tests/signals.rs` of `belljar-hvf`, 10 tests on the hypervisor from `signals.c`, run three times in a row with the others: the frame and every register restored (a register changed in the context), a thread blocked in `read` cut short by `tgkill` with and without `SA_RESTART` (the jobserver of `cargo`), a sleep cut short, a masked signal, `kill` of a child that never calls the sentry, a signal to oneself, `SIGPIPE`, `SIGCHLD` with a wait and with a sleep, the alternate stack.
- Unit tests of `Crew`: an interrupt ends one wait or sleep, once, only its thread's, and one sent early is kept.
- Two faults the hypervisor tests found: a delivery after a wait used the tables of another space (the walk of the tables is the space last noted: `note_space` is called first now), and ending another process gave its memory back through the caller's space and zeroed the caller's program (the processor enters the victim's space first).

Not verified: a handler on a signal that interrupts code that computes (not carried); Linux's own signal conformance tests (deferred with conformance); Windows behaviour (crosscheck only builds and lints).

## Consequences

- The jobserver of `cargo` works: a thread that waits in `read` is ended by `tgkill`.
- A program that loops without a call is not reached by a handled signal. A fatal one stops it, by the host's stop of its threads.
- `SIGSEGV` handlers (Rust's stack-overflow message) are accepted and never run.
- Every call pays the `active` test, and the walk costs 1.3% to 2.3% more (Results). A thread that is sent a signal pays more, until its next call finds nothing due.
- A program that is killed while it computes is stopped by the host's stop of its threads, the way `exit_group` stops them.

## Alternatives considered

- **Deliver at any time, with a timer interrupt to the sentry.** Needs the sentry's EL1 to take an IRQ from the program, with the virtual timer, and a SIMD record in every frame. Not needed for a program that makes calls; left for a program that does not, as the next ADR on signals if one needs it.
- **Wake a waiter through its futex word.** Wakes the other waiters of the word, and has no word for a sleep. A flag per slot reaches exactly the thread.
- **Keep every pending signal with its own `siginfo`.** A standard signal does not queue, so the last send's is all a program can see.
