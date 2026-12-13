+++
id = "ta8g"
title = "Node runs: epoll, event counters and more"
date = 2026-12-11
needs = ["pk2y", "dpam", "pae9", "vaev", "synu", "fr7h"]
amends = ["pk2y", "synu", "fr7h"]
supersedes = []

[[claims]]
id = "c1"
text = "A counter adds what is written to it and gives its count on read, a semaphore counter gives one at a time, and a write of all ones is refused"
check = "test crates/belljar-linux/tests/events.rs::a_counter_adds_on_write_and_gives_its_count_on_read"

[[claims]]
id = "c2"
text = "A counter refuses unsupported flags and answers fstat, lseek, mmap and ioctl as an event counter does, and at most 32 counters are open"
check = "test crates/belljar-linux/tests/events.rs::a_counter_checks_its_flags_and_answers_as_a_file_with_no_name"

[[claims]]
id = "c3"
text = "A read of an empty counter waits for a write from another thread"
check = "test crates/belljar-linux/tests/events.rs::a_blocking_read_of_an_empty_counter_waits_for_a_write"

[[claims]]
id = "c4"
text = "epoll_ctl refuses an unknown descriptor, a set in a set, a file and a set's own descriptor with Linux's errors"
check = "test crates/belljar-linux/tests/events.rs::epoll_ctl_follows_linux"

[[claims]]
id = "c5"
text = "A level-triggered entry is reported while ready, and a wait with nothing ready blocks until a write"
check = "test crates/belljar-linux/tests/events.rs::a_level_triggered_entry_is_reported_while_ready_and_a_wait_blocks_until_a_change"

[[claims]]
id = "c6"
text = "A wait with a time limit gives up at that time"
check = "test crates/belljar-linux/tests/events.rs::a_wait_with_a_limit_gives_up_at_its_time"

[[claims]]
id = "c7"
text = "An edge-triggered entry reports each change once"
check = "test crates/belljar-linux/tests/events.rs::an_edge_triggered_entry_reports_each_change_once"

[[claims]]
id = "c8"
text = "A one-shot entry reports once until it is changed again"
check = "test crates/belljar-linux/tests/events.rs::a_one_shot_entry_reports_once_until_it_is_changed"

[[claims]]
id = "c9"
text = "A wait reports no more events than it was asked for"
check = "test crates/belljar-linux/tests/events.rs::a_wait_reports_at_most_max_events"

[[claims]]
id = "c10"
text = "A description that closes leaves every set, a duplicate keeps the entry, and at most 32 sets exist"
check = "test crates/belljar-linux/tests/events.rs::a_closed_description_leaves_every_set_and_a_closed_set_is_free_again"

[[claims]]
id = "c11"
text = "ppoll reports a counter and a set as ready"
check = "test crates/belljar-linux/tests/events.rs::ppoll_reports_a_counter_and_a_set"

[[claims]]
id = "c12"
text = "An entry of a socket reports the peer's close when it is asked for"
check = "test crates/belljar-linux/tests/events.rs::an_entry_of_a_socket_reports_the_peers_close_as_asked"

[[claims]]
id = "c13"
text = "capget reports no capability to the program"
check = "test crates/belljar-linux/tests/events.rs::capget_reports_no_capability"

[[claims]]
id = "c14"
text = "io_uring calls are refused, so a program falls back to epoll"
check = "test crates/belljar-linux/tests/events.rs::io_uring_is_not_there_so_a_program_falls_back"

[[claims]]
id = "c15"
text = "getsockopt answers a socket pair's buffer sizes and a zero error"
check = "test crates/belljar-linux/tests/events.rs::getsockopt_gives_a_pairs_buffers_and_no_error"

[[claims]]
id = "c16"
text = "shutdown ends one side of a socket pair, and the close of the pair frees what is left"
check = "test crates/belljar-linux/tests/events.rs::shutdown_ends_a_side_of_a_pair_and_its_close_frees_the_rest"

[[claims]]
id = "c17"
text = "shutdown of a descriptor that is not a socket is ENOTSOCK"
check = "test crates/belljar-linux/tests/events.rs::shutdown_of_what_is_not_a_socket_is_enotsock"

[[claims]]
id = "c18"
text = "Code written at run time runs after the program reads the cache type register and cleans and invalidates caches by address"
check = "test crates/belljar-hvf/tests/events.rs::code_written_at_run_time_runs_after_the_cache_instructions_a_jit_uses"

[[claims]]
id = "c19"
text = "An epoll wait ends when another thread adds to a counter, and the edge is reported once"
check = "test crates/belljar-hvf/tests/events.rs::an_epoll_wait_ends_when_another_thread_adds_to_a_counter_and_an_edge_is_reported_once"

[[claims]]
id = "c20"
text = "Round trips between two threads that wait in epoll complete"
check = "test crates/belljar-hvf/tests/events.rs::round_trips_that_wait_in_epoll_complete"

[[claims]]
id = "c21"
text = "Node on the pinned root prints, runs a timer, reads a file through the thread pool and runs a worker thread"
check = "test crates/belljar-hvf/tests/node.rs::node_runs_what_a_harness_needs"
+++
# ADR ta8g: Node runs: epoll, event counters and more

## Context

Step 6 of the sandbox design is a harness on Node in a world. [ADR wpuj](../6-quality/wpuj-the-build-gate-from-potions-packs.md) met the build gate, and the loop of 2026-12-11 left Node first: Node 26 stopped at its 20th call, `epoll_create1`.

Facts, from `strace -f` of `node -e 'console.log(1+1)'` and of a `child_process.spawn` of `/bin/ls`, on the root of this ADR (below), in a Linux container on 2026-12-11:

- Node's event loop is libuv's: each loop makes an epoll set (`epoll_create1(EPOLL_CLOEXEC)`), a pipe and an event counter (`eventfd2(0, EFD_CLOEXEC|EFD_NONBLOCK)`), adds them with `epoll_ctl` (the counter `EPOLLIN|EPOLLET`, edge-triggered, the pipe `EPOLLIN`) and waits in `epoll_pwait(…, 1024, -1 or 0, NULL, 8)`. Three loops start with `node -e`: the main one, the one of the `DelayedTaskScheduler` thread and the platform's; six threads in all.
- Before each loop, libuv tries `io_uring_setup(256, …)` and goes on without it on an error (`EPERM` in the container).
- Node asks `capget` (version 3, its own PID) 15 times at start.
- A child process: three `socketpair(AF_UNIX, SOCK_STREAM|SOCK_CLOEXEC)`, then `getsockopt(SOL_SOCKET, SO_RCVBUF)` and `SO_SNDBUF` on each end, then `clone(CLONE_VM|CLONE_VFORK|SIGCHLD)` with a stack of its own, `dup3` of the ends onto 0 to 2, `execve`; the parent `ioctl(FIONBIO)` its ends, adds them to its epoll set, and `shutdown(fd, SHUT_WR)` the child's input when it has nothing to write. `SIGCHLD` cuts the waiting `epoll_pwait` short with `EINTR`.

Facts, from Node in a world with the calls above built, on 2026-12-11:

- V8 then stopped with a guest fault of syndrome `0x6232c061`: exception class `0x18`, a trapped `mrs x3, ctr_el0`. A JIT reads `CTR_EL0` for the cache line sizes and cleans and invalidates the lines of the code it wrote (`dc cvau`, `ic ivau`). Linux lets a program do both (`SCTLR_EL1.UCT` and `UCI` set); belljar's `SCTLR_EL1` left both clear, so either traps to the sentry, which does not answer it.

The root: Wolfi's packages of `measurements/belljar/step-6h/packages.txt` in the organisation's repository (potion's userland set 2026.12.10, `nodejs-26` 26.15.0-r0, `libuv` 1.53.0, ICU 79; 59 packages), installed by apk as potion's userland installer does and packed by carboy, by `make-root.sh` next to it: 213.8 MB, digest `52d5ebba…e0cc`, the same in two builds.

## Decision

1. **Event counters.** `eventfd2(initval, flags)` makes a description of a new kind, `Slot::Event`, over one of `EVENTFDS` (32) counters: a 64-bit count, with `EFD_SEMAPHORE`, `EFD_NONBLOCK` and `EFD_CLOEXEC`; any other flag is `EINVAL`, no counter left `ENFILE`. A write of 8 bytes adds (all ones is `EINVAL`), a read of 8 takes the count, or 1 for a semaphore; fewer than 8 bytes is `EINVAL`. A read of 0, or a write past `0xffff_ffff_ffff_fffe`, is `EAGAIN` without blocking, and otherwise waits. `fstat` is mode 0600, `lseek` `ESPIPE`, `mmap` `ENODEV`, `FIONREAD` `ENOTTY`; `FIONBIO`, `fcntl` and the close-on-exec mark as for any description; `fcntl(F_GETFL)` is `O_RDWR`.
2. **Epoll sets.** `epoll_create1(flags)` makes a description `Slot::Epoll` over one of `EPOLL_SETS` (32) sets; the entries of every set are one table of `EPOLL_ENTRIES` (256). `epoll_ctl` follows Linux: `EPOLL_CTL_ADD`, `MOD` and `DEL` of an entry keyed by the descriptor and its description, with `EBADF`, `EINVAL` (not a set, the set itself, an unknown bit or operation, `EPOLLEXCLUSIVE` with `MOD`), `EEXIST`, `ENOENT` and `ENOSPC`. A pipe, a socket, a counter and a standard stream can be added; a file, a folder and a device are `EPERM`, as Linux refuses a file with no poll; a set in a set is not carried (`EINVAL`). The entry names the description, so a duplicate keeps it, and the last close of the description removes it from every set, as on Linux.
3. **The wait.** `epoll_pwait` (a limit in milliseconds, negative for none) and `epoll_pwait2` (a `timespec`, null for none) write up to `maxevents` (1 to Linux's `EP_MAX_EVENTS`, else `EINVAL`) entries that are ready as `struct epoll_event` of aarch64, 16 bytes. Ready is what `poll` says ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)), with an error and a hang-up whether asked or not, and `EPOLLRDHUP` for a socket whose peer is gone. Level-triggered by default; `EPOLLET` reports an entry again only when its description changed since its last report (each pipe and counter has a change counter); `EPOLLONESHOT` reports once until `MOD`. With nothing ready, the wait is ADR synu's: on the poll word, which any change of a pipe **or a counter** now moves, for its limit, kept across the wakes; a signal cuts it short with `EINTR`. The signal mask is not applied, as for `ppoll`. `ppoll` and an epoll wait share one function for what a descriptor is ready for, so `ppoll` also reports a counter and a set (readable when an entry is ready).
4. **A JIT's cache instructions.** `SCTLR_EL1` sets `UCT` (bit 15) and `UCI` (bit 26), as Linux does: a program reads `CTR_EL0` and cleans and invalidates caches by address. Stage-1 permissions still apply to `dc cvau`. `DZE` (`dc zva` for a program) stays clear: no program asked for it, and setting it changes the C library's `memset`, which wants its own measurement.
5. **`capget`.** The world's process holds no capability: versions 1 to 3 give zeroed sets (one or two), an unknown version is written back as version 3 with `EINVAL`, or 0 when no data is asked; a negative PID is `EINVAL`, one that names no process `ESRCH`. `capset` is not carried.
6. **io_uring is not there.** `io_uring_setup`, `io_uring_enter` and `io_uring_register` are `ENOSYS`, so libuv falls back to epoll and its thread pool. It is a refusal with a known fallback, not a guess: every call with no answer still ends the run with its number.
7. **A socket pair's options and shutdown** ([ADR fr7h](fr7h-socket-pairs-as-two-pipes.md)). `getsockopt(SOL_SOCKET)` answers `SO_RCVBUF` and `SO_SNDBUF` with the pipe's 65,536 bytes and `SO_ERROR` with 0; any other option or level is `ENOPROTOOPT`; on a descriptor that is not a socket `ENOTSOCK`. `shutdown(fd, how)`: `SHUT_RD` closes the reading side (a read is the end, the peer's write is `EPIPE`), `SHUT_WR` the writing side (the peer reads the end, a write is `EPIPE` after `SIGPIPE` unless `MSG_NOSIGNAL`), `SHUT_RDWR` both, any other `how` `EINVAL`; twice changes nothing, and the last close closes only what is left. `setsockopt` is not carried.
8. **The root and its test.** The Node root is the caller's, made by the organisation's `measurements/belljar/step-6h/make-root.sh`, as the build gate's is ([ADR wpuj](../6-quality/wpuj-the-build-gate-from-potions-packs.md)): belljar gains no code for it. An opt-in test of the local 30-minute group runs Node on it, pinned by digest.
9. **Not carried, and said so:** `inotify` (Node's `fs.watch`, call 26, still ends the run); a netlink socket (`os.networkInterfaces()` throws `EACCES`, as `socket` is refused); `/proc/stat` and `/proc/cpuinfo` (`os.cpus()` is an empty list); a fair order among more ready entries than `maxevents` (the first in the table are reported first); `setsid` (git's `commit` calls it, the next ADR).

### Results

Measured with ledgerbook on 2026-12-11 on the Apple M5 Pro, load average 2 to 3 from other work; the specs in the organisation's `measurements/belljar/step-6h`; the before is the merge of ADRs 0059 and 0060 (`b64aeff`), built in a worktree, interleaved with the after; ticks of 24 MHz.

| Measure | Result | Batch |
|---|---|---|
| Node 26 starting and printing, the whole command: in a world (`belljar run`), against `docker run` of the same root (Docker Desktop's VM kept running), 10 runs each | world 63.4 ms (56.1 to 67.6), Docker 145.1 ms (142.1 to 148.3) | `20261211T192659-54f2` |
| The same with one child process through the shell (`execSync('echo sub')`) | world 64.6 ms (59.1 to 68.1), Docker 149.6 ms (140.2 to 167.4) | `20261211T192659-54f2` |
| 2,000 round trips between two threads, release: over two event counters waiting in `epoll_pwait`, against two pipes waiting in `ppoll` | epoll 381,495 (346,468 to 415,924), 7.9 µs a trip; `ppoll` 413,695 (333,103 to 484,225): within the noise | `20261211T192658-5db9` |
| The pipe calls before and after, release: 2,000 writes and reads of 4 KiB, 2,000 round trips waiting in `read`, 2,000 waiting in `ppoll` | 15,551 against 15,698; 435,413 against 426,037; 368,182 against 412,488: each within the noise | `20261211T192654-9071`, `20261211T192656-1af6` |
| The whole read of `ws-100000`, debug, 20 runs each | before 507,969 (489,888 to 522,507), after 514,397 (504,775 to 539,056): within the noise; both above the gate of 500,000 on this loaded sitting | `20261211T192647-f356` |
| `null_call`, `fstat`, `read_and_seek`, `open_close_in_folder`, 100,000 each, debug | after against before: 73,197 / 70,379; 95,474 / 95,648; 166,249 / 160,568; 266,995 / 260,004: each within the noise | `20261211T192632-3b9b` |

- **The after's medians are 0 to 4 % above the before's** in each of three sittings of the walk and the calls (`20261211T192250-436f`, `20261211T192307-8fee`, `20261211T192434-3a1e`, `20261211T192447-bbdf` and the rows above), with overlapping ranges. Looked for: the first build tested for io_uring before the `read` and `fstat` cases of every descriptor call (moved among the process calls), cleaned the epoll sets at every last close (now behind one test), and dispatched the epoll calls before the file calls (now after them). A one-off build with the old `SCTLR_EL1` read the tree in 494,244 ticks against 492,581 with the new and 484,727 before (`20261211T192536-a4e5`): the cache bits cost nothing. What is left is not found, and is within the noise.
- **The walk gate's figure is not judged here:** the before itself is above 500,000 on this sitting. A quiet machine is needed, as ADR y7fh already says.
- A first run of `pipes.toml` recorded 20 runs that did not pass (`20261211T192304-771d`): its `ppoll` cells print no `write_read`, so they are a spec of their own, `poll.toml`. A first run of `node.toml` recorded 40 (`20261211T192316-42f0`): Node's output is not JSON, so the spec sets `output = "none"` and keeps the wall time.

### Tests

- `tests/events.rs` of `belljar-linux`, 17 tests: a counter's adds, takes, semaphore, limits and the largest count; its flags, stat, seek, map and `ioctl`, and 32 counters then `ENFILE`; a blocking read woken by another thread's write; `epoll_ctl`'s errnos in Linux's cases, the standard streams in a set, a set not read; a level-triggered entry reported while ready, a wait that blocks on the poll word and is woken by a write, a hang-up; a wait that gives up at its limit, after a wake for what is left; an edge reported once per change and again after `MOD`; a one-shot entry; `maxevents`; a closed description leaving every set while a duplicate keeps it, 32 sets then `ENFILE`; `ppoll` of a counter and a set; `EPOLLRDHUP`; `capget`'s versions and errnos; io_uring `ENOSYS`; `getsockopt`'s options and errnos; `shutdown` of each side, twice, and the pipes freed by the close; `shutdown` of what is not a socket. The random calls of `tests/properties.rs` include the eight new calls.
- `tests/events.rs` of `belljar-hvf`, from `events.c`: an edge-triggered `epoll_pwait` with no limit waits 15 ms or more for another thread's write and reports it once, then one with a limit of 30 ms answers 0 after 25 ms and before 2 s; code written at run time runs after `mrs ctr_el0`, `dc cvau` and `ic ivau` (it faults with the old `SCTLR_EL1`, checked); 1,000 round trips through `epoll_pwait`.
- `tests/node.rs` of `belljar-hvf`, opt-in (local 30-minute group): on the pinned root, `node -e` prints; a timer; a file read through the thread pool; a file written to the layer and read back; a worker thread; `execSync`; `spawn` with its output through a socket pair and its status; `spawnSync`'s status 3; a child killed with `SIGTERM`; a hash. Ran on 2026-12-11: passed.

Not verified: Node's own test suite in a world; a set with many busy entries (each wait looks at every entry of the table); `EPOLLET` on a pipe that changes between a report and its read (each change is an edge, as on Linux); Linux's and Windows' behaviour (crosscheck runs the tests in a Linux container and under Wine, which do not run a world).

## Consequences

- Node runs a harness's work in a world: its event loop, V8's code, the thread pool, worker threads, child processes with their output, signals and status, and files in a layer. Started and printing, it takes 63 ms for the whole command, against Docker's 145 ms on the same root.
- A world has at most 32 counters, 32 sets and 256 entries. `node -e` uses three of each kind; five child processes at once take 30 of the 31 pipes, so the sixth of a harness's concurrent commands is `ENFILE` (seen with `exec` five at once: the fifth failed so). More pipes are the next limit to raise.
- An epoll wait shares ADR se77's poll word: a change of any pipe or counter wakes every waiting poll and epoll wait, which look again. Spurious wakes grow with the waiters and the changes.
- A program may clean and invalidate its own cache lines and read the cache geometry, as on Linux; the geometry is the host's, so a machine definition that hides it would trap `CTR_EL0` again and answer a fixed value.

## Alternatives considered

- **Answer epoll with `ENOSYS` and let libuv fall back.** libuv has no fallback from epoll on Linux. Rejected.
- **A wait word for each set.** A change would have to find the sets that hold its description and move each word; one word is ADR synu's choice, and the round trip through epoll costs what one through `ppoll` does. Kept until a measurement with many waiters asks for it.
- **Emulate `CTR_EL0` and the cache instructions in the sentry** (trap them and answer). A fixed value would hide the host, but each cache line a JIT cleans would cost a trap, and V8 cleans every page of code it writes. Rejected for now; the machine definition may take it later.
- **Answer every call with no answer `ENOSYS`.** Node would go further on its own, but a program would get a wrong answer where it expects a working call, silently. Rejected: only calls with a known fallback are refused so.
