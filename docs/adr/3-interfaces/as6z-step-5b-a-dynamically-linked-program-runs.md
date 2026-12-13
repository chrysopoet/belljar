+++
id = "as6z"
title = "Step 5b: a dynamically linked program runs"
date = 2026-12-10
needs = ["4bc4", "55nn", "4757", "2qux", "rncn", "tu5k"]
amends = ["4757", "tu5k"]
supersedes = []

[[claims]]
id = "c1"
text = "A position-independent program is placed at the start of program memory, and a fixed program at its own addresses"
check = "test crates/belljar-linux/src/elf.rs::a_position_independent_program_starts_at_the_memorys_start"

[[claims]]
id = "c2"
text = "A static program is placed where its segments say"
check = "test crates/belljar-linux/src/elf.rs::a_static_program_is_placed_where_it_says"

[[claims]]
id = "c3"
text = "A dynamic program's interpreter is placed after it"
check = "test crates/belljar-linux/src/elf.rs::a_dynamic_program_gets_its_interpreter_after_it"

[[claims]]
id = "c4"
text = "A dynamic program runs through its interpreter, which is told the auxiliary vector, and the program then runs"
check = "test crates/belljar-hvf/tests/dynamic.rs::a_program_with_an_interpreter_runs_through_it"

[[claims]]
id = "c5"
text = "A program whose interpreter the image lacks is refused, naming the interpreter's path"
check = "test crates/belljar-hvf/tests/dynamic.rs::an_interpreter_the_image_lacks_is_refused_by_name"

[[claims]]
id = "c6"
text = "A position-independent program with no interpreter runs and is told no base address"
check = "test crates/belljar-hvf/tests/dynamic.rs::a_position_independent_program_without_an_interpreter_runs_where_it_is_placed"

[[claims]]
id = "c7"
text = "A file that is not an aarch64 program is refused with the not-aarch64 error before the image maps"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_program_that_is_not_static_aarch64_is_refused_before_mapping"

[[claims]]
id = "c8"
text = "Damaged program files are loaded or refused and never panic"
check = "test crates/belljar-linux/src/elf.rs::mutated_files_never_panic"

[[claims]]
id = "c9"
text = "The stack holds argc, argv, envp and the auxiliary vector"
check = "test crates/belljar-linux/src/elf.rs::the_stack_holds_argc_argv_envp_and_the_auxiliary_vector"

[[claims]]
id = "c10"
text = "Real glibc programs (true, cat, ls, dash, git --version) run through the real loader"
check = "test crates/belljar-hvf/tests/dynamic.rs::real_dynamically_linked_programs_run"

[[claims]]
id = "c11"
text = "The process is process 1 of user 0 with an 8 MiB stack limit, a fixed machine name, and no change to limits is allowed"
check = "test crates/belljar-linux/tests/answers.rs::the_process_is_one_process_of_uid_0_with_fixed_limits_and_name"

[[claims]]
id = "c12"
text = "A signal handler is accepted and the old one reads back as the default"
check = "test crates/belljar-linux/tests/answers.rs::a_signal_handler_is_accepted_and_the_old_one_reads_as_the_default"

[[claims]]
id = "c13"
text = "The clocks count real time and monotonic time from the world's start, and an unknown clock is EINVAL"
check = "test crates/belljar-linux/tests/answers.rs::the_clocks_count_from_the_worlds_start"

[[claims]]
id = "c14"
text = "The null, zero, full and random devices answer as Linux does, and random bytes come from the host"
check = "test crates/belljar-linux/tests/answers.rs::the_devices_answer_as_linux_does_and_random_bytes_come_from_the_host"

[[claims]]
id = "c15"
text = "A standard stream is a pipe, the working folder is the root, and getcwd writes /"
check = "test crates/belljar-linux/tests/answers.rs::the_standard_streams_are_pipes_and_the_working_folder_is_the_root"

[[claims]]
id = "c16"
text = "faccessat answers by mode and refuses a write to a sealed world"
check = "test crates/belljar-linux/tests/answers.rs::faccessat_says_whether_a_path_exists_and_refuses_a_write_to_a_sealed_world"

[[claims]]
id = "c17"
text = "statfs and the extended attributes answer as a read-only system with no attributes"
check = "test crates/belljar-linux/tests/answers.rs::statfs_and_the_extended_attributes_of_a_sealed_world"

[[claims]]
id = "c18"
text = "fcntl reports flags, duplicates, grants every lock with none held, and fadvise is accepted on a file and ESPIPE on a stream"
check = "test crates/belljar-linux/tests/answers.rs::fcntl_reports_flags_duplicates_image_files_and_grants_every_lock"

[[claims]]
id = "c19"
text = "statx gives what newfstatat gives"
check = "test crates/belljar-linux/tests/answers.rs::statx_gives_what_newfstatat_gives"

[[claims]]
id = "c20"
text = "ioctl on a device descriptor is ENOTTY"
check = "test crates/belljar-linux/tests/devices.rs::a_device_on_descriptor_0_does_not_take_the_calls_that_start_with_an_address"

[[claims]]
id = "c21"
text = "socket is refused with EACCES"
check = "test crates/belljar-linux/tests/pipes.rs::socketpair_checks_its_arguments_and_gives_its_flags"

[[claims]]
id = "c22"
text = "Every protection combination is accepted and none is refused as unsupported"
check = "test crates/belljar-linux/src/heap.rs::every_protection_is_accepted_and_none_is_refused_as_unsupported"

[[claims]]
id = "c23"
text = "mprotect and munmap act on the loaded segments below the base"
check = "test crates/belljar-linux/src/heap.rs::the_loaded_segments_below_the_base_take_mprotect_and_munmap"

[[claims]]
id = "c24"
text = "A fixed mapping in the image is the file's own address or ENOSYS, a fixed mapping in the arena is a copy, and NOREPLACE over pages in use is EEXIST"
check = "test crates/belljar-linux/tests/filemap.rs::a_loaders_fixed_and_runnable_mappings"
+++
# ADR as6z: Step 5b: a dynamically linked program runs

## Context

Step 5 of [ADR 4bc4](../1-product/4bc4-belljar-product.md) is set out in [ADR ddns](../8-process/ddns-what-step-5-and-6-still-need.md). [ADR tu5k](../4-data/tu5k-step-5a-mmap-of-an-image-file.md) gave file mappings. Until now the loader took only a static aarch64 executable: it refused `PT_INTERP` and `ET_DYN`, and the test programs were written with raw system calls. Every real program a project uses (`git`, `sh`, `rustc`, `cargo`, `ld`) is dynamically linked against glibc or musl, and starts through the dynamic loader named by its `PT_INTERP`.

Facts checked on 2026-12-10, on this Mac, with a Debian 13 arm64 root (glibc 2.41) copied from the crosscheck Linux image by `measurements/belljar/step-5b/make-root.sh` in the organisation repository (28 entries, 7.6 MB image, carboy digest `c94fa645…815b`):

- **Every program there is `ET_DYN` with `PT_INTERP` `/lib/ld-linux-aarch64.so.1`.** `/lib` is a link to `usr/lib`, and the name in it a link to the loader's file: the interpreter is reached through two links.
- **glibc's loader reads the auxiliary vector at start** (`AT_PHDR`, `AT_PHNUM`, `AT_BASE`, `AT_ENTRY`, `AT_PAGESZ`, `AT_RANDOM`, `AT_HWCAP`, `AT_SECURE`, `AT_EXECFN` and the ids), maps each library with `mmap` of the file, then `MAP_FIXED` over its own reservation for each segment, and calls `mprotect` with `PROT_EXEC` on code and `PROT_READ` on RELRO.
- **Before `main`, glibc and the programs make calls the sentry did not answer:** `set_tid_address`, `set_robust_list`, `rseq`, `prlimit64`, `getrandom`, `rt_sigaction`, `rt_sigprocmask`, `sigaltstack`, `uname`, `getpid`, `getuid` and its kin, `ioctl(TCGETS)`, `clock_gettime`, `faccessat`, `fcntl`, `statx`, `prctl`, `sched_getaffinity`; `ls` adds `statfs` and the xattr calls, `git` adds `getcwd` and `socket` probes.

## Decision

1. **The loader takes a position-independent program and its interpreter** (`elf.rs`, `mac.rs`).
   - `ET_EXEC` is placed at its addresses as before; `ET_DYN` is placed at the start of the program's memory (`0x4020_0000`).
   - A `PT_INTERP` names a path that is read from the image, through its links (40 at most, as a path in the world resolves, [ADR rncn](../4-data/rncn-step-4c-a-world-writes-a-layer-and-spills.md) decision 9). The interpreter is placed at the next 2 MiB boundary after the program, and the world starts at its entry.
   - A program names an interpreter the image does not hold, or no image is given: `Error::InterpreterNotFound { path }`, code `interpreter_not_found`, exit 2.
   - **Breaking:** `Error::NotStaticAarch64` is renamed `Error::NotAarch64Program`, code `not_aarch64_program`, since a dynamic program is now one belljar loads.
   - Program headers are validated at the boundary as before: every segment inside the program's memory, sizes and offsets inside the file. A mutation test gives 20,000 damaged files to `read` and `load`; each loads or is refused, none panics.
2. **The stack carries the full auxiliary vector:** `AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ` (4096), `AT_BASE` (the interpreter's base, 0 without one), `AT_FLAGS`, `AT_ENTRY` (the program's), `AT_UID`, `AT_EUID`, `AT_GID`, `AT_EGID` (0), `AT_PLATFORM` (`aarch64`), `AT_HWCAP` and `AT_HWCAP2` (0), `AT_CLKTCK` (100), `AT_SECURE` (0), `AT_RANDOM` (16 bytes from the host's `/dev/urandom`) and `AT_EXECFN`.
   - `AT_HWCAP` 0 says the CPU has no optional feature, so a C library takes its plain paths. Announcing the features the vCPU has is a later step, with its measurement.
3. **The image is executable at EL0.** A loader maps a library's code from the image's file pages ([ADR tu5k](../4-data/tu5k-step-5a-mmap-of-an-image-file.md)), so the image's blocks no longer carry UXN. They stay read-only.
4. **Protections are accepted and not enforced.** This amends [ADR 4757](../2-design/4757-runtime-guest-memory.md) and [ADR tu5k](../4-data/tu5k-step-5a-mmap-of-an-image-file.md), which refused `PROT_EXEC` and kept anonymous memory writable only by refusing protections.
   - `mmap` and `mprotect` accept every combination of `PROT_READ`, `PROT_WRITE` and `PROT_EXEC`; a bit outside them is `EINVAL`. The arena stays readable, writable and executable, and the image read-only, whatever is asked.
   - `mprotect` and `munmap` act on the loaded segments too (`Heap::with_floor`), as a loader's RELRO and unmapping of its gaps need.
   - The sandbox is the VM's boundary, not the page protections inside it: a program that writes its own code harms only its world. Enforcing them is a later step.
5. **`MAP_FIXED` and `MAP_FIXED_NOREPLACE` are answered** (amends [ADR 4757](../2-design/4757-runtime-guest-memory.md) and [ADR tu5k](../4-data/tu5k-step-5a-mmap-of-an-image-file.md)).
   - Anonymous: the range is taken from the arena at the address asked, zeroed, and given; `FIXED_NOREPLACE` over a range in use is `EEXIST`.
   - A file: a copy in the arena at the address asked. In the image's range, a fixed mapping succeeds only at the file's own address with no write asked, and is the file's pages; anywhere else in the image it is `ENOSYS`.
   - Outside the program's memory, `ENOMEM`.
6. **The process calls** (`process.rs`): the world is one process, pid 1, uid and gid 0.
   - `getpid`, `getppid` (0), `gettid`, `getuid` and its kin, `set_tid_address`, `set_robust_list`, `rseq` (`ENOSYS`, so glibc goes on without it), `prlimit64` (the stack's and the descriptors' limits, the rest unlimited; a change is `EPERM`), `uname` (`Linux`, `belljar`, `6.12.0-belljar`, `aarch64`), `sched_getaffinity` (one CPU), `prctl` (`PR_SET_NAME`, `PR_SET_DUMPABLE`, `PR_SET_VMA` accepted, `PR_GET_NAME`, `PR_GET_DUMPABLE` and `PR_CAPBSET_READ` answered, others `EINVAL`).
   - **Signals:** `rt_sigaction`, `rt_sigprocmask` and `sigaltstack` are accepted, and nothing is delivered. A world has one thread and no other process to signal it.
   - `ioctl` is `ENOTTY`: no descriptor is a terminal.
7. **Clocks** come from the guest's counter and the host's wall time at the world's start (written in the control block at +56): `clock_gettime`, `clock_getres` and `gettimeofday` are answered in the guest, with no exit. The layer's times ([ADR rncn](../4-data/rncn-step-4c-a-world-writes-a-layer-and-spills.md)) use the same `Clock`.
8. **Devices and standard streams** (`device.rs`).
   - `/dev/null`, `/dev/zero`, `/dev/full`, `/dev/random` and `/dev/urandom` open in every world, whatever the image holds. A read of a random device is forwarded to the host as `getrandom`, which the host answers from its own random source.
   - Descriptors 0, 1 and 2 are pipes: a read of 0 is the end of input, `close` of any of them answers 0.
   - `getcwd` answers `/`.
9. **File-control calls:** `faccessat` and `faccessat2` (by the entry's mode, as uid 0 would be answered), `statx` (through `newfstatat`), `statfs` and `fstatfs` (a read-only file system, or a writable one with a layer), `fcntl` (`F_GETFD`, `F_SETFD`, `F_GETFL`, `F_SETFL`, `F_DUPFD` and `F_DUPFD_CLOEXEC` of a file or folder; a lock is accepted, and `F_GETLK` finds none, as no other process holds one), `flock` (accepted), `fadvise64` (0), the xattr calls (no attribute is kept: `ENODATA` or an empty list; a set is `EROFS` in a sealed world, `ENOTSUP` with a layer), and `socket` and `socketpair` (`EACCES`: a world has no network).
10. **The host answers** `getrandom`, `writev` to descriptors 1 and 2, and `exit` as well as `exit_group`.

### Results

| Claim | Checked by | Result |
|---|---|---|
| A program with an interpreter runs through it, the interpreter found through links and told the auxiliary vector | `tests/dynamic.rs` `a_program_with_an_interpreter_runs_through_it` (seven checks of the vector in the stand-in loader, then `main: ok`) | passes |
| An interpreter the image lacks is refused by name | `an_interpreter_the_image_lacks_is_refused_by_name` | passes |
| A position-independent program with no interpreter runs where it is placed | `a_position_independent_program_without_an_interpreter_runs_where_it_is_placed` | passes |
| Real glibc programs run through the real loader | `real_dynamically_linked_programs_run` (opt-in, the pinned Debian root): `true`, `cat /work/README.md`, `ls /work`, `dash -c 'echo $((6 * 7))'`, `git --version` | passes; by hand also `ls -la`, and `git status` gives git's own error for a folder that is not a repository |
| Any damaged ELF loads or is refused, never panics | `elf.rs` unit test, 20,000 mutated files | passes |
| Random calls of the new numbers never panic and give a Linux errno or a forward | `tests/properties.rs` | passes |
| The new answers are Linux's | `tests/answers.rs`, `tests/filemap.rs`, `heap.rs` unit tests and `heap.c` on the hypervisor | pass |

**Measured** with ledgerbook, in the organisation repository's `measurements/belljar/step-5b/`, on the final code.

Start-up (spec `startup.toml`, measurement `belljar-step-5b-startup`, batch `20261210T184139-856d`, 10 runs a cell after 2 warm-up runs): wall time of the whole command, from starting it to its end, warm.

| Program | belljar (median, range) | `docker run --rm` of the source image (median, range) |
|---|---|---|
| `true` | 27.2 ms (24.0–40.6) | 107.8 ms (103.1–116.7) |
| `ls -la` | 28.8 ms (23.6–36.9) | 109.2 ms (102.8–113.6) |
| `git --version` | 30.2 ms (26.2–37.1) | 106.6 ms (100.8–112.2) |

The ranges do not overlap: belljar starts and ends a dynamically linked program in about a quarter of the time Docker takes, with Docker's VM already running. belljar's peak memory, 75 to 82 MiB, is its whole process with its VM. Docker's 30 MiB is the client alone, as the container runs in Docker's VM, so the two are not compared.

The cost to the file calls (specs `calls.toml` and `walk.toml`, measurements `belljar-step-5b-calls` and `belljar-step-5b-walk`). Before is the base commit `7cca9e3`, built in a worktree; the cells are interleaved, 10 runs each. The process and device answers come before the file calls in the sentry's dispatch.

- **The first build checked a device's name by filling the path a second time** on every `openat`, `newfstatat` and `faccessat`. The open of a missing name took +13% (batch `20261210T183952-a93b`), and the walk of ws-100000 +3.7% (`20261210T184008-0642`).
- **Fixed:** the five bytes `/dev/` are looked at in place first, so the path of any other file is filled once ([ADR 778s](778s-paths-are-filled-in-place.md)).
- **After the fix** (batches `20261210T184056-eb45` and `20261210T184114-36a4`), ticks of 24 MHz:

| | before (median, range) | after (median, range) | per operation |
|---|---|---|---|
| walk of ws-100000 | 395,028 (391,479–398,982) | 401,620 (399,595–412,257) | +1.7%, 16.5 to 16.7 ms; ADR jf7t's gate is 20 ms |
| open and close in a folder, 100,000 | 173,484 (171,075–176,867) | 174,569 (173,070–177,125) | within the noise |
| open of a missing name, 100,000 | 94,942 (91,849–96,390) | 98,058 (95,312–100,219) | +1.3 ns |
| read and seek, 100,000 | 104,429 (103,020–105,728) | 107,365 (106,678–109,167) | +1.2 ns |
| `fstat`, 100,000 | 57,468 (56,481–59,853) | 60,742 (59,611–62,454) | +1.4 ns |

The rest, about 1 ns a call, is the two matches that now come first. It is kept: the walk stays under its gate.

## Consequences

**Positive**
- A dynamically linked program of a real distribution runs in a world unchanged, through its own loader, with libraries mapped from the image's pages.
- A dynamically linked program starts, runs and ends, with belljar's own process start, in a median of 27 to 30 ms, about a quarter of `docker run`'s time.
- Every call a C library makes at start is answered by Linux's rules or refused with Linux's errno; none is answered by a guess.

**Negative**
- **Each file call costs about 1 ns more,** and the walk of ws-100000 1.7% more, for the process and device answers that come first.
- **Page protections are not enforced** inside a world. A program can write its code or its RELRO. The VM's boundary still holds.
- **No signal is delivered.** A program that waits for a signal, or relies on `SIGPIPE`, does not get it.
- **One process, one thread.** `clone`, `fork`, `execve`, `pipe2`, `wait4` and the futex are not answered: `git` beyond `--version` on a repository, a shell running a command, and `cargo` need them. They are the next steps.
- **`AT_HWCAP` is 0,** so a C library takes its plain paths, slower than the vCPU allows.
- **The program's memory is 62 MiB.** `rustc` needs more; a larger region is a later step.
- A breaking change of the error code `not_static_aarch64` to `not_aarch64_program`; the schema snapshot changes with it.
- Linux and Windows are built, linted and tested in a container by `crosscheck` (Linux on arm64, Windows under Wine). The hypervisor platform is macOS only; behaviour on Windows is not verified.

## Alternatives considered

- **Load the libraries in the host and give the program a prepared image of memory.** Rejected: it is a second dynamic loader to keep, and it diverges from what the program's own loader does. The program's own loader runs unchanged.
- **Enforce protections now, with a page table per mapping.** Rejected for this step: it costs a TLB flush on every change, glibc changes protections dozens of times at start, and the sandbox's boundary is the VM. Measured and decided when a caller needs it.
- **Refuse the signal calls.** Rejected: glibc and every shell install handlers at start and stop on a refusal. Accepting them and delivering nothing is what a single-threaded world with no other process can honestly do.
- **Give `rseq` a registration.** Rejected: glibc goes on without it when it is `ENOSYS`, and a world has one thread.
- **Read the interpreter from the host's file system.** Rejected: nothing outside the image is reachable ([ADR 4bc4](../1-product/4bc4-belljar-product.md)).
