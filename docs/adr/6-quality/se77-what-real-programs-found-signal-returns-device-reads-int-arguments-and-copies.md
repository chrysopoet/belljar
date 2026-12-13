+++
id = "se77"
title = "What real programs found"
date = 2026-12-11
needs = ["as6z", "dpam", "vaev", "3byb"]
amends = ["as6z", "dpam", "vaev"]
supersedes = []

[[claims]]
id = "c1"
text = "A handler set with no restorer returns through the code the sentry writes in the frame"
check = "test crates/belljar-linux/tests/signals.rs::a_handler_set_with_no_restorer_still_returns_through_the_frames_code"

[[claims]]
id = "c2"
text = "A device on descriptor 0 does not take the calls whose first argument is an address, such as mmap and brk"
check = "test crates/belljar-linux/tests/devices.rs::a_device_on_descriptor_0_does_not_take_the_calls_that_start_with_an_address"

[[claims]]
id = "c3"
text = "A descriptor argument is an int, so AT_FDCWD with zero upper bits is still the working folder"
check = "test crates/belljar-linux/tests/devices.rs::a_descriptor_is_an_int_so_at_fdcwd_with_zero_upper_bits_is_still_the_working_folder"

[[claims]]
id = "c4"
text = "copy_file_range, sendfile and splice are ENOSYS, so a copy falls back to read and write"
check = "test crates/belljar-linux/tests/devices.rs::the_kernel_side_copies_are_not_carried_so_a_copy_falls_back_to_read_and_write"

[[claims]]
id = "c5"
text = "Reads of /dev/urandom, /dev/zero and /dev/null answer as Linux does"
check = "test crates/belljar-hvf/tests/devices.rs::random_zero_and_null_answer_as_linux_does"

[[claims]]
id = "c6"
text = "A shell runs a subshell, a command substitution and a command, and waits for each"
check = "test crates/belljar-hvf/tests/dynamic.rs::real_dynamically_linked_programs_run"
+++
# ADR se77: What real programs found

## Context

Until now the sentry was tested with programs written for it and with a few Debian programs that ran once and exited. On 2026-12-11 the toolchain's own `cargo build` was run in a world for the first time, over a root of 952 MB copied from the Linux container (`measurements/belljar/step-6a/make-root.sh`, a stand-in for potion's packs), started by Debian's `dash`. It found six defects in what earlier ADRs approved, each reproduced by a smaller program before it was fixed:

- **A handler never returned.** [ADR vaev](../3-interfaces/vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) took the handler's return address from the program's `sa_restorer`, and refused to deliver (the process ends with `SIGSEGV`) when it is 0. glibc on aarch64 gives 0, because the kernel's native arm64 delivery ignores `sa_restorer` and returns through its own code. So `dash -c '(exit 0)'` died on `SIGCHLD`, and a program's `kill(getpid(), SIGUSR1)` hung.
- **A read of `/dev/urandom` was an unanswered `read`.** The sentry changes the call to `getrandom` and forwards it, but the vectors forward the frame as the program left it, so the host saw `read` ([ADR as6z](../3-interfaces/as6z-step-5b-a-dynamically-linked-program-runs.md) tested it only against a fake host).
- **Any call that begins with an address of 0 was a call on descriptor 0 when that is a device.** `ld.so` maps a library with `mmap(NULL, …)`; with `</dev/null` as standard input, the first argument 0 named the device and the answer was `ENODEV` ("cannot create shared object descriptor"). The same hit `brk(0)`.
- **A descriptor was read as 64 bits.** A C library may load `AT_FDCWD` (−100) into a register with the upper 32 bits zero; the kernel reads an `int`. The sentry compared the whole register, so `unlinkat`, `statx` and the calls like them were `EBADF` for a folder of the layer (Rust's `remove_dir_all` is one).
- **`ioctl(FIONBIO)` on a pipe was `ENOTTY`.** Rust's standard library sets blocking mode that way and panics on an error ([ADR dpam](../3-interfaces/dpam-descriptions-pipes-and-duplicates.md) answered only `FIONREAD`).
- **`copy_file_range` and `sendfile` were unanswered calls,** which end the run. Rust's `fs::copy` tries them, and falls back to `read` and `write` on `ENOSYS`; it tries them because `linkat` is `EPERM` ([ADR 3byb](../3-interfaces/3byb-the-small-calls-of-a-build-proc-self-exe-getrusage-linkat-fchown.md)).

Facts, checked on 2026-12-11 on a real kernel (the container, aarch64): `struct sigaction` of `rt_sigaction` is `{handler, flags, restorer, mask}`, the mask at offset 24 (a program that set the mask at offset 16, as a three-field struct, got no mask); the native signal return does not read `restorer`.

## Decision

1. **A handler returns into code the sentry writes in its frame.** The frame has, above its frame record, 16 bytes of code: `mov x8, #139` and `svc #0`, which the sentry writes as data and makes visible to instruction fetch (`Memory::sync_code`, [ADR 72jc](../3-interfaces/72jc-execve-the-sentry-loads-a-program.md)). The handler's link register is its address. The program's `sa_restorer` is kept and read back by `rt_sigaction` as it was given, and never used, as on arm64. A handler is delivered whether `sa_restorer` is 0 or not. `rt_sigreturn` is unchanged: it reads the frame at the stack pointer.
2. **A forwarded call is written into the frame.** When a step is `Forward { nr, args }`, the sentry writes `nr` into `x8` and the six arguments into `x0` to `x5` first, so the host answers the call the sentry chose: `getrandom` for a read of `/dev/urandom`, a write to descriptor 1 or 2 for a write to a duplicate of them.
3. **A call is a call on a device only when its first argument is a descriptor.** `read`, `pread64`, `write`, `pwrite64`, `writev`, `lseek`, `fstat`, `newfstatat`, `getdents64` and `ioctl` are; `mmap`, `brk` and the rest are not. `ioctl` on a device is `ENOTTY` (none is a terminal). `mmap` of a device descriptor is `ENODEV` where it always was, in the file-mapping code.
4. **A descriptor argument is an `int`.** At the entry of a call, the low 32 bits of each argument that is a C `int` are sign-extended: the first of the calls on a descriptor or with a `dirfd` (`close`, `read`, `write`, `openat`, `unlinkat`, `newfstatat`, `statx`, `getdents64`, `fcntl`, `ioctl`, `wait4`, `kill`, …), the second of `dup3`, `tgkill` and `symlinkat`, the third of `linkat`, `renameat` and `renameat2`. The calls are one bit each in a table, so a call pays two shifts and two tests.
5. **`ioctl` on a pipe, a socket and a standard stream** answers `FIONBIO` (the description's non-blocking flag is set from the `int` the argument points to), `FIOCLEX` and `FIONCLEX` (close-on-exec of the descriptor), as well as `FIONREAD`.
6. **`copy_file_range`, `sendfile` and `splice` are `ENOSYS`:** a program that copies falls back to `read` and `write`, and a call the sentry does not carry is answered, not fatal. Every other unknown call stays fatal (deny by default); making `ENOSYS` the answer for all of them is a policy change for the owner (the deferred ADR).
7. **Not carried, and said so:** a program linked to run at 0x400000 (`ET_EXEC`, such as Debian's `gcc` driver, which `execve` answers `ENOEXEC`: the program's addresses start at 0x4020_0000), and an image over 1 GiB. Both stop the build gate and are for the deferred ADR.

### Results

Measured on 2026-12-11 on the Apple M5 Pro with ledgerbook, the specs in `measurements/belljar/step-5o`, load average 3 to 4 from other work; the before is the merge of ADR 3byb (`47aa70d`), built in a worktree, and interleaved with the after. Item 4 is on every call; a first version that looped over a list of argument numbers was measured too (`20261211T040432-12ba`, `20261211T040505-a8ea`: walk +1.1%, `null_call` +2.6%) and replaced by the table.

| Measure | Result | Batch |
|---|---|---|
| The whole read of `ws-100000`, debug, 20 runs each | before 487,685 (482,359 to 567,169), after 493,980 (490,355 to 502,934): **+1.3%**, the ranges overlap, under the gate of 500,000 (ADR vaev decision 10) with 1.2% left | `20261211T040617-3e0b` |
| `null_call`, 100,000, debug, 10 runs | before 62,551 (58,720 to 64,168), after 65,620 (64,752 to 67,605): +4.9%, 1.3 ns a call, the ranges do not overlap | `20261211T040635-a438` |
| `read_and_seek`, `open_close_in_folder`, `fstat` | +3.2%, +0.8% and +1.1%, within the noise for the last two | the same |

The gate has 1.2% left, and a cost of 1.3 ns on every call. The next change on the call path must make room, and the cheaper lock ([ADR dyyp](../8-process/dyyp-what-steps-5-and-6-still-need-after-kept-vcpus.md), item 5) is where.

### Tests

- `tests/signals.rs` of `belljar-linux`: the frame's code and the link register, for a handler set with `sa_restorer` and (a new test) with 0, and `rt_sigreturn` from it. `tests/signals.rs` of `belljar-hvf`: every case now sets its handler as glibc does (no `SA_RESTORER`, `sa_restorer` 0), so the ten cases of the hypervisor run the new return.
- `tests/devices.rs` of `belljar-linux`: `mmap` and `brk` with a device on descriptor 0 (fails before the fix), a read and an `ioctl` on that device, a descriptor with `AT_FDCWD` zero-extended and with garbage in the upper bits through `mkdirat`, `openat`, `write`, `close`, `statx` and `unlinkat`, and the three copies as `ENOSYS`. `tests/devices.rs` of `belljar-hvf`, from `devices.c`: `/dev/urandom` read twice (the bytes differ and are not zero: fails before the fix, with the host's `UnknownCall`), `/dev/zero` and `/dev/null`.
- `tests/dynamic.rs` of `belljar-hvf` (opt-in, the pinned Debian root): `dash` runs a subshell, a command substitution and a command and waits for each.
- The root of `step-6a` and the `cargo build` of `tools/fsworkload` in it ran by hand, as the way the defects were found; its compile step passes (`rustc` runs, the library is built, `cargo` copies), and the link step does not (decision 7).

Not verified: the whole `cargo build` in a world, `rt_sigsuspend` (dash's `wait` in the background, the next unanswered call it showed), Windows behaviour (crosscheck only builds and lints).

## Consequences

- Programs that set a handler through glibc run it and return; the ten signal cases of the hypervisor now check that path.
- `cargo` starts `rustc`, which compiles; the first object of the toolchain's own build is made in a world.
- Every call pays 1.3 ns and the walk's gate has 1.2% left.
- A program whose first argument is a descriptor of a device is answered by the device only for the calls that name a descriptor: a call like `fcntl` or `close` on it takes the ordinary paths, as it did.

## Alternatives considered

- **Keep the program's `sa_restorer` and write a trampoline only when it is 0.** Two paths for one behaviour, and the kernel never uses the program's.
- **A trampoline page at a fixed address.** A new mapping in every space; the frame's own code costs 16 bytes of stack and no mapping.
- **Truncate in each place a descriptor is read** (`slot`, `desc_index`, `base`, `base_path`, and the comparisons with `AT_FDCWD`). Cheaper on the walk, and about thirty places to keep right. The table is one place.
- **`EXDEV` for `copy_file_range`.** `ENOSYS` is what the call is: not carried.
- **`ENOSYS` for every unknown call.** It makes a refusal quiet; whether to is a decision about deny by default, which is the owner's.
