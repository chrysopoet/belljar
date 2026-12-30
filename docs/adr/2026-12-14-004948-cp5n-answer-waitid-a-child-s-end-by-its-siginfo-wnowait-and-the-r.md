+++
id = "chrysopoet/belljar/cp5n"
area = "interfaces"
needs = ["chrysopoet/belljar/as6z", "chrysopoet/belljar/dpam"]

[[claim]]
id = "c1"
text = "waitid reports an ended child's exit status in a siginfo with CLD_EXITED and SIGCHLD, reaps it, and a second wait is ECHILD"
check = "test crates/belljar-linux/tests/processes.rs::waitid_reports_an_ended_child_in_a_siginfo_and_reaps_it"

[[claim]]
id = "c2"
text = "waitid with WNOWAIT leaves the child to be waited for again"
check = "test crates/belljar-linux/tests/processes.rs::waitid_with_wnowait_leaves_the_child_to_be_waited_for_again"

[[claim]]
id = "c3"
text = "waitid with WNOHANG and a running child gives 0 and a zeroed siginfo, and with no child it is ECHILD"
check = "test crates/belljar-linux/tests/processes.rs::waitid_with_nohang_gives_zero_and_a_zeroed_siginfo"

[[claim]]
id = "c4"
text = "waitid reports a child killed by a signal as CLD_KILLED with the signal"
check = "test crates/belljar-linux/tests/processes.rs::waitid_reports_a_child_killed_by_a_signal_as_cld_killed"

[[claim]]
id = "c5"
text = "waitid refuses an unknown which, an unknown option, and options with none of WEXITED, WSTOPPED or WCONTINUED, with EINVAL"
check = "test crates/belljar-linux/tests/processes.rs::waitid_refuses_what_linux_refuses"

[[claim]]
id = "c6"
text = "A spawn of a missing program in Node gives its error and the world goes on"
check = "test crates/belljar-hvf/tests/node.rs::node_spawns_a_missing_program_and_gets_its_error"
+++
# Answer waitid: a child's end by its siginfo, WNOWAIT, and the refusals Linux gives

## Context

A spawn of a program that is not there ends in the sentry with `waitid`, syscall 95, which it does not answer. libuv makes the child, the child's `execve` fails and the child ends, and libuv reaps it with `waitid(P_PID, pid, &info, WEXITED, NULL)`. In a world the program stops with "the program made system call 95, which belljar does not answer" (measured 2026-12-14 with the Node root of ADR 0061: `spawnSync('/bin/nope')`). A shell's `wait` makes the same call, which the plan's item `waitid-mincore` lists.

Facts that limit the decision:

- `wait4` ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)) already matches children by pid, by group and as any child, reaps an ended child with its status, answers `WNOHANG` with 0 and `ECHILD` when no child matches, and blocks on the process's counter otherwise. `waitid` has the same waiting and the same children, and differs in what it answers.
- Linux's `waitid(which, upid, infop, options, rusage)` writes a 128-byte `siginfo_t` for the child: `si_signo` SIGCHLD, `si_pid`, `si_uid`, `si_code` (`CLD_EXITED` for an exit, `CLD_KILLED` for a signal), `si_status`. With `WNOHANG` and no child ended it writes zeroes and returns 0.
- `WNOWAIT` leaves the child waitable; without it the child is reaped, as with `wait4`.
- `waitid` needs one of `WEXITED`, `WSTOPPED` or `WCONTINUED`, or `EINVAL`. No child stops or continues in a world (as ADR as6z says of `wait4`), so only `WEXITED` ever answers.

## Current State

`waitid` (syscall 95) is answered in `belljar-linux/src/proc.rs`, beside `wait4`, with the same process table and waits:

1. **Which children.** `P_ALL` is any child; `P_PID` the child with pid `upid`; `P_PGID` a child in group `upid`, or in the caller's group when `upid` is 0. Any other `which` (including `P_PIDFD`, which is not carried) is `EINVAL`.
2. **Options.** `WEXITED`, `WNOHANG`, `WNOWAIT`, `__WNOTHREAD`, `__WALL` and `__WCLONE` are accepted. `WSTOPPED` and `WCONTINUED` are accepted and never report, as in `wait4`. A bit outside these is `EINVAL`, and so is a call with none of `WEXITED`, `WSTOPPED` or `WCONTINUED`.
3. **An ended child.** `infop` gets a 128-byte `siginfo_t`: `si_signo` 17 (SIGCHLD), `si_errno` 0, `si_code` `CLD_EXITED` (1) with `si_status` the exit status, or `CLD_KILLED` (2) with `si_status` the signal, `si_pid` the child's pid, `si_uid` 0. The child is reaped and its space goes back, exactly as `wait4` does it, unless `WNOWAIT` is given, in which case it is not reaped and a later wait reports it again. `rusage` is zero-filled when given.
4. **No child ended.** With `WNOHANG` the call returns 0 and `infop` gets zeroes (no `si_signo`), when `infop` is not null. Without it the call waits on the process's counter, as `wait4` does.
5. **No child matches** is `ECHILD`, as in `wait4`. A pointer the program cannot write is `EFAULT`.

The reaping that `wait4` and `waitid` share is one function in `proc.rs`, so a change to a reap is made in one place.

## Consequences

- A spawn of a missing program works in a world: libuv reports `ENOENT` (or the child's status 127 through `waitid`) as it does on Linux, and a shell's `wait` returns.
- `wait4`'s and `waitid`'s reaping is one code path, so a fix to one reaches the other.
- `waitid`'s `WNOWAIT` is a peek at a child's end; a program that peeks and then waits with `wait4` gets the same child.
- Stopped and continued children are never reported, so a program that waits for a stop waits for ever, as it does with `wait4` in a world with no job control.

## Alternatives considered

- **Answer `waitid` by forwarding it to the host.** The host would wait for a process of its own, not the world's, so the answer would be wrong.
- **Map `waitid` onto `wait4` and build `siginfo` in the sentry.** It is what this ADR does, but for `wait4`'s status only: `WNOWAIT` cannot be done that way, since `wait4` always reaps.
- **Refuse `waitid` with `ENOSYS`.** libuv's spawn would report a failure for a program that is there, and a shell's `wait` would fail.
- **Answer `P_PIDFD` too.** A pidfd is a descriptor for a process, a new kind of description; no program of the measured set asks for one. Refused with `EINVAL` until a measurement needs it.
