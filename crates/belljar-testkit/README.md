# belljar-testkit

## Linux replay

`cargo test --locked --offline -p belljar-hvf --test replay` compares the
same static ARM64 program across two fresh VMs, each running seeds 7, 0
and 7 with separate layers. The expected lines in `tests/replay.rs` in
belljar-hvf came from Linux 6.18.60 on ARM64, UID and GID 65534. The
reference executable had SHA-256
`a766f2134cb6ca96d719331f272c3b7fa5b020621ba523e46ce68fbce7289124`.

To reproduce, build belljar-testkit on Apple silicon. Copy its
`OUT_DIR/replay.elf` to an empty fixture directory as executable `probe`,
add an empty mode 0666 file `protected` and mount the directory read-only
at `/fixture` on Linux. As an unprivileged user in a new writable directory
per seed, link `protected` to `/fixture/protected` with `ln -s`, run
`/fixture/probe 7` or `/fixture/probe 0` and check that `item` contains
only the seed byte. Belljar protects the same file with World::read_only.
Compare the transcript and exit code exactly. The program checks positive
stable process identity, descriptor usability after close, mapped bytes
and monotonic ordering instead of comparing specific IDs, addresses or times.

The minimized failing input is seed 7 with `item` already containing 7.
Both Linux replays and both Belljar controls reported an existing descriptor
in the second field, refused exclusive creation and exited 3. Successful
descriptor numbers can vary. A separate control substitutes ENOENT for
EBADF on a closed descriptor. Unsupported call 1000 is reported separately.
These cases cover a small set of raw calls, without a libc or a scheduler
equivalence claim.

Test programs, a scripted platform, and the contract every platform passes.

- **The programs** are C with raw system calls, built with `clang` for `aarch64-linux-gnu` and linked statically with `ld.lld` by `build.rs` (`pie_interp` and `pie_main` position-independent, the second naming the first as its interpreter, [ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)), only in a build for macOS on Apple silicon, the one platform that runs them ([ADR zyq4](../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)). Elsewhere the crate has no programs and needs neither tool.

  | Program | Does |
  |---|---|
  | `read_tree` | Walks the tree and reads every file; prints each pass's ticks, the files, the bytes and a checksum. Arguments: the passes, then the part of the walk (0 whole, 1 one read a file, 2 open and close only, 3 the folders only), then `w` to write `written.txt` first |
  | `write_tree` | Creates, writes, renames, links, truncates and removes files and folders through the layer, checking each answer; prints `FAIL` for a check that fails |
  | `fifo` | Makes a FIFO in the layer and opens it at its path from two processes, each way, with and without `O_NONBLOCK`, and as both ends; prints `FAIL` for a check that fails |
  | `spill_big` | Writes MiB of a pattern to one file (argument: the MiB, 80 by default), then reads it back and checks every byte |
  | `map_shift` | A file mapping at an address the image's own mapping cannot show ([ADR tu5k](../../docs/adr/2026-12-10-174524-tu5k-image-file-mappings.md)): `shift`, `write`, `unmap`, `fork`, `stdout`, `threads`, `reuse`, `exec` (listed in `programs/map_shift.c`) |
  | `copies` | The sentry's copies ([ADR x397](../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)): `read FILE` at every alignment of the file and the buffer and at lengths around each step of the copy, checking the bytes beside it; `fork`, a fork's two block copies, every byte; `threads M`, M rounds of a fork's copies with a second thread alive, two threads of the child and the parent writing the same blocks ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)) |
  | `map_files` | Reads every file twice, by mapping it (`map`, the default) or by reading it into one buffer of 1 MiB (`read`), summing every 8-byte word; prints one JSON line with each pass's ticks and the sum ([ADR tu5k](../../docs/adr/2026-12-10-174524-tu5k-image-file-mappings.md)) |
  | `cat`, `exit_status`, `unknown_call`, `fault` | One file to standard output; status 42; a call nothing answers; a write to the sentry's memory |
  | `bench_calls` | 100,000 calls of each kind the sentry answers on `ws-100000`, as one JSON object of ticks |
  | `threads` | Raw `clone` with glibc's flags, joined through the cleared ID word and the futex ([ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md)); its first argument is the case: `sum`, `pingpong`, `create`, `calls`, `many`, `group`, `busy`, `fault`, `last`, `sleep` (listed in `programs/threads.c`) |
  | `exec` | `exec PATH ARG0…` replaces itself with `PATH` with `FROM=exec` in the environment; `exec chain N` replaces itself with itself N times; a refusal prints `execve refused: N` and exits 4 ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)) |
  | `auxv` | Prints `AT_HWCAP` and `AT_HWCAP2` from its auxiliary vector, a line each ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)) |
  | `args` | Its own `_start` checks that every register is clear, then prints `registers: clear` or `not clear`, its arguments and its environment ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)) |
  | `tty` | A terminal the caller gives ([ADR hku3](../../docs/adr/2026-12-15-020854-hku3-a-terminal-the-caller-gives-linux-s-terminal-calls-answered.md)): `attrs` reads its settings, size and foreground group and sets it raw; `signal` reads it with handlers for `SIGINT` and `SIGWINCH`; `name` finds its name as `ttyname` does and opens `/dev/tty` (listed in `programs/tty.c`) |
  | `stdio` | The standard streams and the working folder ([ADR hf8d](../../docs/adr/2026-12-15-013631-hf8d-the-first-program-s-start-its-environment-its-working-folder.md)): `cwd` prints its working folder; `streams` writes to descriptors 1 and 2 apart, says whether descriptor 1 is a pipe and not a terminal, and copies its input with `readv`; `slow` prints a line, sleeps 500 ms and prints another (listed in `programs/stdio.c`) |
  | `fork` | `fork` ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)): `private`, `many N`, `chain`, `calls`, `ids`, `exec`, `socket`, `cwd`, `self`, `memory`, `tables`, `threads`, `bench M MIB`, `touch MIB` (listed in `programs/fork.c`) |
  | `devices` | Devices ([ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md)): `/dev/urandom` read twice, `/dev/zero`, `/dev/null`; prints `devices ok` |
  | `signals` | Signals ([ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md); handlers set as glibc does, with no restorer, [ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md)): `handler`, `eintr`, `restart`, `sleep`, `mask`, `kill`, `pipe`, `chld`, `chldsleep`, `altstack`, `suspend`, `alarm`, `alarmkill`, `bench M` (listed in `programs/signals.c`) |
  | `spawn` | Processes ([ADR as6z](../../docs/adr/2026-12-10-184358-as6z-processes-and-programs.md)): `vfork` and `execve` of itself by its `argv[0]`, then `wait4`; `status N`, `shared`, `concurrent N`, `threads`, `futex`, `bench M` (listed in `programs/spawn.c`) |
  | `regs_at_start` | The registers a program starts with ([ADR jup3](../../docs/adr/2026-12-10-105750-jup3-world-resets-a-kept-platform.md)): which general, SIMD and system registers are not zero, as JSON; `fill` leaves a marker in them, `thread` reports a thread's SIMD registers (listed in `programs/regs_at_start.c`) |
  | `pipes` | Pipes and duplicates ([ADR dpam](../../docs/adr/2026-12-11-000643-dpam-descriptors-pipes-and-events.md)): `self` (a pipe, and standard output pointed at it with `dup2` and back), `threads N` (N bytes across a pipe between two threads, every byte checked), `poll` (a `ppoll` that waits for a write and for a close from a thread that sleeps first, and one that gives up on time), `pollbench M` (M round trips between two threads that wait in `ppoll`; one JSON line of ticks), `select` and `selectbench M` (the same two with `pselect6` and a signal mask, the set and the time left checked; [ADR dpam](../../docs/adr/2026-12-11-000643-dpam-descriptors-pipes-and-events.md)), `sockbench M` (M round trips over a socket pair with `sendto` and `recvfrom`; one JSON line of ticks), `bench M` (M rounds of a 4 KiB write and read, then M round trips between two threads; one JSON line of ticks) |
  | `events` | Event counters, epoll sets and a JIT's cache instructions ([ADR dpam](../../docs/adr/2026-12-11-000643-dpam-descriptors-pipes-and-events.md)): `wait` (an edge-triggered `epoll_pwait` with no limit waits for a counter a thread adds to after 20 ms, then one with a limit of 30 ms answers 0), `cache` (reads `CTR_EL0`, writes an instruction, cleans and invalidates it by address and runs it), `bench M` (M round trips between two threads over two counters, each waiting in `epoll_pwait`; one JSON line of ticks) |
  | `inotify` | inotify in a world with a layer ([ADR dpam](../../docs/adr/2026-12-11-000643-dpam-descriptors-pipes-and-events.md)): `watch` (a thread makes, writes, closes, renames and removes a file in a watched folder while the first waits in a blocking `read`; the events in order), `bench M` (M one-byte writes, then M with the folder watched; one JSON line of ticks), `plain M` (the first M alone, with no inotify call) |
  | `link` | Sockets whose connections leave the world ([ADR nz4h](../../docs/adr/2026-12-15-002347-nz4h-a-boundary-port-every-crossing-of-a-world-goes-to-the-caller.md)): `socket FAMILY`, `echo PORT`, `unix PATH`, `poll PORT`, `epoll PORT`, `refused PORT`, `peer PORT`, `shut PORT` (listed in `programs/link.c`) |
  | `forever` | Never ends on its own, for a cancel ([ADR qsu9](../../docs/adr/2026-12-11-104134-qsu9-command-line.md)): `spin` loops with no call, `sleep` sleeps in `nanosleep`, `threads` spins on two threads while the first sleeps; prints `started`. `work N` does N million rounds of arithmetic and ends, for a fixed load |
  | `locks` | Locks between processes ([ADR srkc](../../docs/adr/2026-12-10-224225-srkc-threads-locks-and-signals.md)): `flock`, `record`, `deadlock` and `exit` FILE check that a child waits for, or is refused, its parent's lock and print `<case> ok`; `bench N FILE` prints the ticks of N `flock` and record-lock pairs and N hand-offs between two processes |
  | `pause` | A world to keep and clone ([ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)): `pause MIB [thread]` fills MIB MiB, prints `ready MIB`, then reads standard input: `r` prints a checksum of the memory, `w K` writes the first K MiB, `s MS` sleeps, `t` prints the ticks; at its end `read N` |
  | `determinism` | What a deterministic world fixes ([ADR h5d2](../../docs/adr/2026-12-14-215112-h5d2-a-deterministic-mode-one-thread-at-a-time-in-a-fixed-order-a.md)): its clocks, 16 random bytes, `AT_RANDOM`, the CPUs and memory it is told of, then four threads that write, sleep and race on a counter; `counter` reads the counter register itself |
  | `simd_kept` | Fills `v0` to `v31`, makes calls, and checks each register is kept |
  | `heap`, `heap_release`, `heap_loop` | The memory calls ([ADR 2qux](../../docs/adr/2026-12-10-105108-2qux-guest-memory.md)): 20 checks of `brk`, `mmap`, `munmap`, `mprotect` and `madvise` with the zeroing rule, a block given back and mapped again reads as zero, and a loop of allocating and freeing 56 MiB, for the gates of [ADR 2qux](../../docs/adr/2026-12-10-105108-2qux-guest-memory.md) |

- **`LOW_PROGRAMS`** are `exit_status`, `heap`, `threads`, `fork`, `exec`, `args` and `fault` linked again at 0x10000 with `programs/low.ld`, as Go links its programs; `fault` with a decimal address reads it (`low(name)`, [ADR x397](../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)).
- **`measurements/guest-programs/programs.rs`** writes every program to a folder, `<name>.elf`, so a measurement names a program by a path that does not change: `cargo run -p belljar-testkit --example programs -- DIR`.
- **`ScriptedPlatform`** answers runs and snapshots (`then_snapshot`) from a script and fails on demand, on every system. It refuses first what every platform refuses, so a scripted answer never stands in for a refusal.
- **The contract is split by what a platform can do.** Every platform passes the first part; a platform that runs programs passes both.

  | Part | Checks | Runs on | Run against |
  |---|---|---|---|
  | `check_refusals` | What is refused before a world runs, each by its error, with no file left: a cancel before the run, a missing image, a layer file that exists, a clone of a missing snapshot or with a layer, a world with a layer kept | every system | `ScriptedPlatform` (this crate's tests), `HvfPlatform` |
  | `check_platform_contract` | `check_refusals`, and the programs' answers | macOS on Apple silicon | `HvfPlatform`, with the ring off and on |

  `check_platform_contract` runs the programs: the cancel of a run among them ([ADR qsu9](../../docs/adr/2026-12-11-104134-qsu9-command-line.md)), and clones of a running world ([ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)), which a platform may refuse with `SnapshotRefused`, and a deterministic world that gives the same output twice ([ADR h5d2](../../docs/adr/2026-12-14-215112-h5d2-a-deterministic-mode-one-thread-at-a-time-in-a-fixed-order-a.md)).
