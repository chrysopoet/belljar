---
number: 0066
title: "Locks that keep a world's processes apart: flock, record locks and open-file-description locks"
type: piece
status: Approved
date: 2026-12-11
amends: [0027, 0039]
needs: [0027, 0033, 0034, 0039, 0040, 0064]
---
# ADR 0066: Locks that keep a world's processes apart: flock, record locks and open-file-description locks

Approved by the owner on 2026-12-11.

## Context

[ADR 0027](0027-step-5b-a-dynamically-linked-program-runs.md), decision 9, accepted every lock: `flock` answered 0, `fcntl`'s `F_SETLK`, `F_SETLKW`, `F_OFD_SETLK` and `F_OFD_SETLKW` answered 0, and `F_GETLK` found no lock, "as no other process holds one". That was true of a world of one process. Since [ADR 0034](0034-processes-vfork-wait4-and-an-address-space-each.md) a world has processes, 64 since [ADR 0064](0064-64-processes-and-a-table-of-them-apart-from-the-sentry.md), and two of them that lock the same file both get the lock. The principles pass of the last loop found it, and listed it as a defect.

What depends on these locks, checked on 2026-12-11 in each program's documentation:

- **cargo** takes `flock` on its package cache and on a build folder's `.cargo-lock`, first with `LOCK_NB`, then waiting, and prints "Blocking waiting for file lock". Two cargo commands in one world each think they own the folder.
- **SQLite** keeps its database apart with `fcntl` record locks on byte ranges (`F_SETLK`, `F_GETLK`), and its write-ahead log with more of them.
- **Rust's `File::lock`**, Python's `fcntl.flock` and `fcntl.lockf`, and util-linux's `flock` command use the same two calls.

Linux has three kinds of lock, and a program may use any:

| Kind | Call | Owned by | Range | Released |
|---|---|---|---|---|
| `flock` | `flock(fd, op)` | the open-file description | the whole file | at `LOCK_UN`, or when the description's last descriptor closes |
| Record (POSIX) | `fcntl` `F_SETLK`, `F_SETLKW`, `F_GETLK` | the process | a byte range | at `F_UNLCK`, when the process closes any descriptor of the file, or ends |
| Open-file description | `fcntl` `F_OFD_SETLK`, `F_OFD_SETLKW`, `F_OFD_GETLK` | the open-file description | a byte range | at `F_UNLCK`, or when the description's last descriptor closes |

`flock` locks never conflict with the other two; record locks and open-file-description locks conflict with each other. A record lock is not inherited by a `fork`'s child; a `flock` lock is shared with it, as the description is.

## Decision

1. **One table of locks for a world,** outside the sentry, in the `Processes` table its caller gives `Sentry::new` ([ADR 0064](0064-64-processes-and-a-table-of-them-apart-from-the-sentry.md)), so the sentry stays small to make and a static of the table is still all zeroes. It holds up to 128 locks (`LOCKS`), packed at its start: a world's start sets its count to 0, and clears nothing else. Each lock names its file, its first and last byte, its kind and owner (a description for `flock` and open-file-description locks, a process for record locks) and whether it is a write lock. A lock that would need a 129th entry is refused with `ENOLCK`, as Linux refuses one it has no memory for.
2. **A file is named by its entry number,** the `st_ino` that `fstat` gives: the image's number for an image entry, which a layer keeps, and the layer's for a new one. So a file opened twice, or once before and once after a change of the layer, is one file to its locks. A pipe is named by its index, a standard stream by its number, and a socket's end, a device, an event counter and an epoll set by their description.
3. **Linux's rules for each call:**
   - `flock`: `LOCK_SH`, `LOCK_EX` and `LOCK_UN`, with `LOCK_NB`; any other is `EINVAL`. A description that holds the other kind of lock converts it as Linux does: the old lock goes first, then the new one is asked for, so a conversion that must wait, or is refused with `LOCK_NB`, leaves the file unlocked by it. A conflict with `LOCK_NB` is `EAGAIN` (`EWOULDBLOCK`).
   - `F_SETLK`, `F_SETLKW`, `F_OFD_SETLK`, `F_OFD_SETLKW`: `struct flock`'s `l_type` (`F_RDLCK`, `F_WRLCK`, `F_UNLCK`), `l_whence` (from the start, the description's offset or the file's end), `l_start` and `l_len` (0 to the end of the file, negative before `l_start`). The range is worked out as Linux's `flock_to_posix_lock` does: a start before 0 is `EINVAL`, a range past the largest offset `EOVERFLOW`. A read lock needs a description open for reading, a write lock one open for writing, or it is `EBADF`. Setting a lock replaces the owner's own locks over the range, splitting them where it falls inside one, and joins it with the owner's locks of the same kind that touch it; `F_UNLCK` cuts the range out of them. A conflict is `EAGAIN` for `F_SETLK`.
   - `F_GETLK` and `F_OFD_GETLK` write the first lock that conflicts, from the start, with its range, kind and `l_pid` (the owner's PID for a record lock, -1 for an open-file-description lock), or set `l_type` to `F_UNLCK` and leave the rest. `F_UNLCK` asked for is `EINVAL`. An open-file-description command with an `l_pid` other than 0 is `EINVAL`.
4. **A lock that must wait waits on a wait word of its own,** the lock word, placed after the processes' words and before the poll word, so the host needs no change: the wait words are counted from `WAIT_WORDS` ([ADR 0033](0033-descriptions-pipes-and-duplicates.md), [ADR 0040](0040-a-poll-that-waits-for-a-pipe.md)). The call is `Step::Block` on it, and is asked again after a wake, as a pipe's read is. Any lock that goes or shrinks moves the word on, and wakes its waiters after the call; each asks again, and the first to find the range free takes it.
5. **A wait for a lock is cut short by a signal** as every wait is ([ADR 0039](0039-signals-delivered-at-a-call-and-interrupting-a-wait.md)): `EINTR`. `flock` and `fcntl` restart after a handler with `SA_RESTART`, as on Linux (amends ADR 0039's list of restartable calls).
6. **A record lock that would close a cycle is `EDEADLK`.** Before a process waits for a record lock another process holds, the sentry follows what that process waits for, as Linux's `posix_locks_deadlock` does: if the chain comes back to the caller, the call is `EDEADLK`. Each thread slot keeps the process it waits for while it waits for a record lock, set when its wait is a `Step::Block` and cleared by any other wait, and every waiter's is cleared when a lock goes. `flock` and open-file-description locks have no such check, as on Linux.
7. **Released when Linux releases them.** A description's `flock` and open-file-description locks go when its last descriptor closes, however it closes (`close`, `dup3` over it, close-on-exec, the end of a process). A process's record locks on a file go when it closes any descriptor of that file, and all of them when it ends. A process whose start failed takes no lock of its parent with it.
8. **A world with no lock pays one test** on `close` and on the release of a description: whether the table has any lock.

9. **The test programs' segments each start on a page of their own** (`programs/program.ld` of `belljar-testkit`, up to 64 KiB pages), so the same program runs in a world and on Linux for a comparison. Linux maps a later segment over a page it shares with an earlier one: a program whose read-only data shared the code's last page lost its execute right there, and ended with `SIGSEGV` in a container, found on 2026-12-11 with the locks program. A world ran it, because belljar gives such a page both segments' rights; that difference is listed as a next step.

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro, load average 2.5 to 3.2. The specs are in the organisation's `measurements/belljar/step-6m`. The before is ADR 0065's code (`6bbe401`), built in a worktree.

| Measure | Result | Batch |
|---|---|---|
| The calls of every world, which `close` and a description's release now pass with one more test (`bench_calls`, 100,000 each, debug, the same program in both, 10 runs each): after against before | null call 67,079 against 68,025 ticks, `open` and `close` in a folder 239,855 against 240,177, `read` and `lseek` 151,924 against 150,305, `fstat` 86,645 against 87,850: all within the noise | `20261211T220121-189b` |
| 10,000 `flock` lock and unlock pairs (`locks bench`, release, 10 runs each): in a world, against `docker run` of the same static program on the same root | world 62 ns a pair (14,896 ticks of 24 MHz, 14,511 to 16,231), Docker 477 ns (114,574, 105,401 to 120,244) | `20261211T220130-3357` |
| 10,000 record read-lock and unlock pairs | world 71 ns a pair (17,119 ticks, 16,524 to 17,762), Docker 485 ns (116,523, 113,520 to 124,970) | `20261211T220130-3357` |
| 10,000 hand-offs of a `flock` lock between two processes, each with a byte through a pipe each way | world 9.4 us a round (2,257,755 ticks, 2,235,492 to 2,279,364), Docker 13.9 us (3,347,233, 3,291,963 to 3,380,487) | `20261211T220130-3357` |

The spreads of each world-against-Docker pair do not overlap. Docker runs the program on its VM's Linux kernel, where each call is a system call of that kernel; in a world the sentry answers a lock without leaving the guest.

The locks program, run in a world of ADR 0065's code, fails each case (checked by hand on 2026-12-11): the child's `LOCK_EX | LOCK_NB` succeeds while its parent holds the lock. In a container, each of its four cases passes, so a world's answers are Linux's on these cases.

### Tests

- `tests/locks.rs` of `belljar-linux` (15 tests): two processes kept apart by `flock`, a waiter on the lock word woken when the lock goes, a forked child sharing a description's lock until the last close, a conversion that lets go first; record locks over ranges, `F_GETLK` naming the holder's PID and range, a lock split by an unlock and joined with its neighbours, a downgrade that lets readers in; a record lock gone with a close of any descriptor of the file, with `dup3` over one, and with its process's end; `EDEADLK` for a cycle, and none once a waiter waits for something else; open-file-description locks owned by the description, meeting record locks, `l_pid` -1, and `EINVAL` for an `l_pid` other than 0; a range from the offset and from the end; `ENOLCK` at 129 locks, and a join that needs no entry still allowed; a lock wait cut short as `EINTR`, and `flock` made again after a handler with `SA_RESTART`; the errors Linux gives for each argument.
- `tests/locks.rs` of `belljar-hvf`, on the hypervisor: the locks program's `flock`, `record`, `deadlock` and `exit` cases, in a world with a layer.
- The opt-in tests (`node.rs`, `dynamic.rs`, `large_image.rs` of `belljar-hvf`) ran on 2026-12-11 after the change of the test programs' layout: passed.

Not verified: Linux's and Windows' behaviour; cargo, SQLite or another real program that locks, in a world (the roots at hand hold none of them); a deadlock check through a chain of more than two processes.

## Consequences

- Two processes in a world that lock the same file are kept apart: two cargo commands, a SQLite database used by two processes, a `flock` around a command.
- A deadlock between two processes waiting for each other's record locks is refused, not a world that hangs. One between `flock` locks, or open-file-description locks, hangs as it does on Linux, until Ctrl-C.
- The table of processes is 4 KiB larger (128 locks of 32 bytes, and a byte for each thread slot), in memory that is zero already.
- The test programs are laid out as a linker lays out a real program, so each can run on Linux as it is.
- A program that relied on every lock succeeding, which no program on Linux does, now waits or is refused.

## Alternatives considered

- **Wait on the poll word.** No new word, but every pipe's change would wake every lock's waiter, and a busy pipe would keep them asking. Rejected.
- **The lock table in the sentry.** One fewer borrow, but 4 KiB more in the sentry's value, which every world's start builds: the cost ADR 0064 took the processes out for. Rejected.
- **`flock` only.** It is what cargo needs, but SQLite's record locks would still all succeed. Rejected.
- **No deadlock check.** Simpler, but a cycle that Linux refuses would hang a world. Rejected.

## Open questions

None.
