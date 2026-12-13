# belljar-testkit

Test programs, a scripted platform, and the contract every platform passes.

- **The programs** are C with raw system calls, built with `clang` for `aarch64-linux-gnu` and linked statically with `ld.lld` by `build.rs` (`pie_interp` and `pie_main` position-independent, the second naming the first as its interpreter, ADR 0023), only in a build for macOS on Apple silicon, the one platform that runs them ([ADR 0008](../../docs/adr/2026-12-10-091019-jf7t-step-4a-the-walk-meets-its-gate.md)). Elsewhere the crate has no programs and needs neither tool.

  | Program | Does |
  |---|---|
  | `read_tree` | Walks the tree and reads every file; prints each pass's ticks, the files, the bytes and a checksum. Arguments: the passes, then the part of the walk (0 whole, 1 one read a file, 2 open and close only, 3 the folders only), then `w` to write `written.txt` first |
  | `write_tree` | Creates, writes, renames, links, truncates and removes files and folders through the layer, checking each answer; prints `FAIL` for a check that fails |
  | `spill_big` | Writes MiB of a pattern to one file (argument: the MiB, 80 by default), then reads it back and checks every byte |
  | `map_shift` | A file mapping at an address the image's own mapping cannot show (ADR 0070): `shift`, `write`, `unmap`, `fork`, `stdout`, `threads`, `reuse`, `exec` (listed in `programs/map_shift.c`) |
  | `copies` | The sentry's copies (ADR 0077): `read FILE` at every alignment of the file and the buffer and at lengths around each step of the copy, checking the bytes beside it; `fork`, a fork's two block copies, every byte; `threads M`, M rounds of a fork's copies with a second thread alive, two threads of the child and the parent writing the same blocks (ADR 0078) |
  | `map_files` | Reads every file twice, by mapping it (`map`, the default) or by reading it into one buffer of 1 MiB (`read`), summing every 8-byte word; prints one JSON line with each pass's ticks and the sum (ADR 0022) |
  | `cat`, `exit_status`, `unknown_call`, `fault` | One file to standard output; status 42; a call nothing answers; a write to the sentry's memory |
  | `bench_calls` | 100,000 calls of each kind the sentry answers on `ws-100000`, as one JSON object of ticks |
  | `threads` | Raw `clone` with glibc's flags, joined through the cleared ID word and the futex (ADR 0026); its first argument is the case: `sum`, `pingpong`, `create`, `calls`, `many`, `group`, `busy`, `fault`, `last`, `sleep` (listed in `programs/threads.c`) |
  | `exec` | `exec PATH ARG0…` replaces itself with `PATH` with `FROM=exec` in the environment; `exec chain N` replaces itself with itself N times; a refusal prints `execve refused: N` and exits 4 (ADR 0028) |
  | `args` | Its own `_start` checks that every register is clear, then prints `registers: clear` or `not clear`, its arguments and its environment (ADR 0028) |
  | `fork` | `fork` (ADR 0034): `private`, `many N`, `chain`, `calls`, `ids`, `exec`, `socket`, `cwd`, `self`, `memory`, `tables`, `threads`, `bench M MIB`, `touch MIB` (listed in `programs/fork.c`) |
  | `devices` | Devices (ADR 0040): `/dev/urandom` read twice, `/dev/zero`, `/dev/null`; prints `devices ok` |
  | `signals` | Signals (ADR 0035; handlers set as glibc does, with no restorer, ADR 0040): `handler`, `eintr`, `restart`, `sleep`, `mask`, `kill`, `pipe`, `chld`, `chldsleep`, `altstack`, `bench M` (listed in `programs/signals.c`) |
  | `spawn` | Processes (ADR 0030): `vfork` and `execve` of itself by its `argv[0]`, then `wait4`; `status N`, `shared`, `concurrent N`, `threads`, `futex`, `bench M` (listed in `programs/spawn.c`) |
  | `regs_at_start` | The registers a program starts with (ADR 0032): which general, SIMD and system registers are not zero, as JSON; `fill` leaves a marker in them, `thread` reports a thread's SIMD registers (listed in `programs/regs_at_start.c`) |
  | `pipes` | Pipes and duplicates (ADR 0029): `self` (a pipe, and standard output pointed at it with `dup2` and back), `threads N` (N bytes across a pipe between two threads, every byte checked), `poll` (a `ppoll` that waits for a write and for a close from a thread that sleeps first, and one that gives up on time), `pollbench M` (M round trips between two threads that wait in `ppoll`; one JSON line of ticks), `select` and `selectbench M` (the same two with `pselect6` and a signal mask, the set and the time left checked; ADR 0069), `sockbench M` (M round trips over a socket pair with `sendto` and `recvfrom`; one JSON line of ticks), `bench M` (M rounds of a 4 KiB write and read, then M round trips between two threads; one JSON line of ticks) |
  | `events` | Event counters, epoll sets and a JIT's cache instructions (ADR 0057): `wait` (an edge-triggered `epoll_pwait` with no limit waits for a counter a thread adds to after 20 ms, then one with a limit of 30 ms answers 0), `cache` (reads `CTR_EL0`, writes an instruction, cleans and invalidates it by address and runs it), `bench M` (M round trips between two threads over two counters, each waiting in `epoll_pwait`; one JSON line of ticks) |
  | `inotify` | inotify in a world with a layer (ADR 0068): `watch` (a thread makes, writes, closes, renames and removes a file in a watched folder while the first waits in a blocking `read`; the events in order), `bench M` (M one-byte writes, then M with the folder watched; one JSON line of ticks), `plain M` (the first M alone, with no inotify call) |
  | `forever` | Never ends on its own, for a cancel (ADR 0052): `spin` loops with no call, `sleep` sleeps in `nanosleep`, `threads` spins on two threads while the first sleeps; prints `started` |
  | `locks` | Locks between processes (ADR 0062): `flock`, `record`, `deadlock` and `exit` FILE check that a child waits for, or is refused, its parent's lock and print `<case> ok`; `bench N FILE` prints the ticks of N `flock` and record-lock pairs and N hand-offs between two processes |
  | `simd_kept` | Fills `v0` to `v31`, makes calls, and checks each register is kept |
  | `heap`, `heap_release`, `heap_loop` | The memory calls (ADR 0009): 20 checks of `brk`, `mmap`, `munmap`, `mprotect` and `madvise` with the zeroing rule, a block given back and mapped again reads as zero, and a loop of allocating and freeing 56 MiB, for the gates of [ADR 0010](../../docs/adr/2026-12-10-105108-2qux-runtime-guest-memory-as-built.md) |

- **`LOW_PROGRAMS`** are `exit_status`, `heap`, `threads`, `fork`, `exec` and `args` linked again at 0x400000 with `programs/low.ld`, as a program built without `-pie` is (`low(name)`, ADR 0041).
- **`examples/programs.rs`** writes every program to a folder, `<name>.elf`, so a measurement names a program by a path that does not change: `cargo run -p belljar-testkit --example programs -- DIR`.
- **`ScriptedPlatform`** answers runs from a script and fails on demand, on every system.
- **`check_platform_contract`** checks any `Platform` against the same cases, on macOS on Apple silicon: the cancel of a run among them (ADR 0052).
