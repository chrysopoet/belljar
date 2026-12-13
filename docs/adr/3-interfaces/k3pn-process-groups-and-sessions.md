+++
id = "k3pn"
title = "Process groups and sessions"
date = 2026-12-11
needs = ["72jc", "pae9", "naan", "vaev", "ta8g"]
amends = ["72jc", "pae9", "vaev"]
supersedes = []

[[claims]]
id = "c1"
text = "A child starts in its parent's group and session, and setsid gives it a new session and a group named by its own number"
check = "test crates/belljar-linux/tests/groups.rs::a_child_starts_in_its_parents_group_and_session_and_setsid_gives_it_its_own"

[[claims]]
id = "c2"
text = "A session leader cannot start another session or leave its group"
check = "test crates/belljar-linux/tests/groups.rs::a_child_starts_in_its_parents_group_and_session_and_setsid_gives_it_its_own"

[[claims]]
id = "c3"
text = "setpgid refuses a target that is not the caller or its child, and a child in another session, as Linux does"
check = "test crates/belljar-linux/tests/groups.rs::setpgid_moves_the_caller_or_its_child_into_a_group_of_its_session"

[[claims]]
id = "c4"
text = "A parent cannot move a child that has called execve, and the child may still move itself"
check = "test crates/belljar-linux/tests/groups.rs::a_child_that_has_called_execve_stays_in_its_group"

[[claims]]
id = "c5"
text = "kill and wait4 name a group: a signal reaches only the group's processes, and a wait reaps only the group's children"
check = "test crates/belljar-linux/tests/groups.rs::kill_and_wait4_name_a_group"

[[claims]]
id = "c6"
text = "PID 1 leads its group and session, getpgid and getsid refuse a number that names no process, and as a session leader it refuses setpgid and setsid with EPERM"
check = "test crates/belljar-linux/tests/answers.rs::the_process_leads_its_group_and_session"

[[claims]]
id = "c7"
text = "A detached child leads its own group, and a kill of the group ends it with SIGTERM"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_what_a_harness_needs"

[[claims]]
id = "c8"
text = "git commits in a new repository and its log shows the commit"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_what_a_harness_needs"
+++
# ADR k3pn: Process groups and sessions

## Context

Node runs in a world since [ADR ta8g](ta8g-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md), and a harness runs git. `git commit` in a world ended the run with `unknown_call` for call 157, `setsid`, on 2026-12-11.

Facts, from `strace -f` of `git commit -q -m one` in a new repository, on step 6h's root (git 2.56.1) in a Linux container on 2026-12-11:

- After the commit, git starts `git maintenance run --auto --quiet --detach`. That process forks, and its parent ends at once; the child calls `setsid()` (answered with its own PID), points its standard streams at `/dev/null` and goes on with the maintenance in the background. git's commit waits only for the first.
- The background child outlives its parent and is reparented to PID 1.

What else asks for groups and sessions:

- libuv's `spawn` with `detached: true` calls `setsid()` in the child, and a harness ends such a child together with its own children with `process.kill(-pid)`, which is `kill` of a negative PID: a signal to a group.
- A shell with job control puts each job in a group with `setpgid` and waits for a job with `wait4` of a negative PID.

[ADR 72jc](72jc-execve-the-sentry-loads-a-program.md) answered `getpgid`, `getsid` and `setpgid` for a world of one process: process 1 leads its group and its session, and may only stay where it is. [ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md) and [ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) took every process of a world as one group, for `wait4` and for `kill` of 0 or a negative PID.

## Decision

1. **Each process has a group and a session.** PID 1 leads both at the start. A child of `vfork` or `fork` starts in its parent's, and `execve` keeps them. PIDs are never reused in a world, so a group's number never names another process. No process has a controlling terminal: a world's output is captured.
2. **`setsid()`**, as Linux: the caller leads a new session and a new group named by its PID, and gets that PID back. A caller whose PID already names a group is `EPERM`, and so is a session leader.
3. **`setpgid(pid, pgid)`**, with Linux's rules and errnos:
   - 0 names the caller, and a `pgid` of 0 is the target's own PID.
   - A negative group is `EINVAL`.
   - The target must be the caller or a child of the caller; anything else is `ESRCH`. A thread's ID that names no process is `EINVAL`.
   - A child in another session is `EPERM`, and a child that has called `execve` is `EACCES`.
   - A session leader stays where it is (`EPERM`), and that includes PID 1.
   - A group other than the target's own PID must exist in the caller's session, or the call is `EPERM`.
4. **`getpgid(pid)` and `getsid(pid)`** answer for any process still in the table, including an ended one not yet reaped, as Linux does. 0 names the caller; any other number is `ESRCH`. The PID arguments of the four calls are C `int`s, sign-extended from their low 32 bits ([ADR se77](../6-quality/se77-what-real-programs-found-signal-returns-device-reads-int-arguments-and-copies.md)).
5. **A signal or a wait that names a group.** This amends ADR vaev and ADR pae9:
   - `kill(0, sig)` signals the caller's group, and `kill(-n, sig)` group `n`.
   - `wait4(0, …)` waits for a child in the caller's group, and `wait4(-n, …)` for a child in group `n`.
   - A group with no process is `ESRCH` for `kill`, and with no child `ECHILD` for `wait4`.
   - `kill(-1, …)` stays as ADR vaev has it.
6. **A background process still ends with its world.** A world ends when PID 1 ends ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)), so git's background maintenance stops then, as it does when a container's first process ends. What it wrote up to then is in the layer. A stopped maintenance can leave git's `objects/maintenance.lock` there: with that file in place, later commits still end 0 and are kept (checked in a container on 2026-12-11: two commits, `git log` shows both), and only the automatic maintenance is skipped.

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro, load average 2. The specs are in the organisation's `measurements/belljar/step-6i`. The before is ADR ta8g (`01076fd`), built in a worktree and run interleaved with the after.

| Measure | Result | Batch |
|---|---|---|
| git's commit of one file in a new repository, the whole command: in a world with a layer, against `docker run` of the same root (Docker Desktop's VM kept running), 10 runs each | world 79.4 ms (74.8 to 91.2), Docker 169.5 ms (153.3 to 175.3) | `20261211T194453-82cb` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug, in ticks of 24 MHz | after against before: 63,803 / 63,957; 85,507 / 82,618; 145,255 / 143,938; 230,837 / 232,062. Each is within the noise. | `20261211T194426-4ac6` |

No call on the path of the walk changed. The one test every call passes (`is_proc_call`) is as it was, and the new calls are arms of the process calls' match, so the walk was not measured again.

### Tests

- `tests/groups.rs` of `belljar-linux`, 4 tests:
  - A child starts in its parent's group and session; `setsid` gives it its own, and a leader cannot start another session or leave its group. An unknown PID is `ESRCH`, and the upper half of the register is not read.
  - `setpgid` puts a child in a group of its own and the next child in the same group. It covers a group that does not exist, a negative group, a sibling and the parent (`ESRCH`), a child moving itself back, a child in another session (`EPERM`) and PID 1 (`EPERM`).
  - A child that has called `execve` is `EACCES` for its parent, and may still move itself.
  - `kill` of a group reaches only its processes, `kill(0)` the caller's group, and a group with no process is `ESRCH`. `wait4` of 0 and of a negative PID reaps only the children of that group.
- `tests/answers.rs`: PID 1, a session leader, is `EPERM` for `setpgid(0, 0)` and for `setsid`. ADR 72jc answered `setpgid(0, 0)` with 0, which Linux does not.
- The random calls of `tests/properties.rs` include `setsid`, `setpgid`, `getpgid`, `getsid` and `kill`.
- `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) gains two cases. In the first, a child spawned with `detached: true` prints, and a kill of its group ends it with `SIGTERM`; if the child led no group, the kill would be `ESRCH` and Node would throw. In the second, git commits in a new repository and its log shows the commit. Ran on 2026-12-11: passed.

Not verified:
- A shell with job control in a world, since its `setpgid` calls are covered only by the unit tests.
- Linux's and Windows' behaviour.

## Consequences

- git's commit runs in a world, with its maintenance in the background until the world ends: 79 ms against Docker's 169 ms.
- A harness can start a command in its own group and end the command and its children with one signal.
- A program that waits for a group or signals one is answered as on Linux; a program that relied on every process being one group no longer is. No program known to belljar did.
- A background process that must outlive PID 1 cannot; a world is one run.

## Alternatives considered

- **Answer `setsid` with the caller's PID and keep one group.** git would run, but `kill(-pid)` would reach every process of the world, PID 1 included, and a child would see a session it does not lead. Rejected: a wrong answer where a working call is expected.
- **Refuse `setsid` with `EPERM`.** git's `daemonize` fails and git goes on without its maintenance, but a detached child in libuv would stay in its parent's group. Rejected for the same reason.
- **Keep a world running until its last process ends.** A background process would finish, but a run would then last as long as a program's daemon does, and a harness waits for its command, not for git's maintenance. Rejected: a world ends with PID 1, as ADR pae9 and a container decide.
