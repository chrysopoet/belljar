+++
id = "55nn"
title = "Step 4a: a static program reads an image"
date = 2026-12-10
needs = ["4bc4", "zyq4", "pk2y"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A file opened by path gives its bytes"
check = "test crates/belljar-linux/tests/answers.rs::openat_and_read_give_the_file_bytes"

[[claims]]
id = "c2"
text = "A read advances through a file and stops at its end"
check = "test crates/belljar-linux/tests/answers.rs::read_advances_and_stops_at_the_end"

[[claims]]
id = "c3"
text = "lseek moves a file's offset from the start, the current position or the end, and refuses an offset before the start"
check = "test crates/belljar-linux/tests/answers.rs::lseek_moves_in_each_whence_and_refuses_bad_ones"

[[claims]]
id = "c4"
text = "A path that does not exist is refused as not found"
check = "test crates/belljar-linux/tests/answers.rs::a_missing_path_is_enoent_and_a_miss_is_recorded"

[[claims]]
id = "c5"
text = "A file opened as a folder is refused as not a directory, and a folder is not read as a file"
check = "test crates/belljar-linux/tests/answers.rs::a_file_is_not_a_directory_and_a_folder_is_not_a_file"

[[claims]]
id = "c6"
text = "A listing gives dot and dot-dot, then the children in the image's order"
check = "test crates/belljar-linux/tests/answers.rs::getdents_lists_dot_dotdot_then_the_children_in_image_order"

[[claims]]
id = "c7"
text = "A listing in several calls gives every entry once"
check = "test crates/belljar-linux/tests/answers.rs::a_small_buffer_gives_every_entry_once_across_calls"

[[claims]]
id = "c8"
text = "A listing buffer too small for one record is refused"
check = "test crates/belljar-linux/tests/answers.rs::a_buffer_too_small_for_one_record_is_einval"

[[claims]]
id = "c9"
text = "A pointer outside the program or into the image is refused as a bad address"
check = "test crates/belljar-linux/tests/answers.rs::pointers_outside_the_program_or_into_the_image_are_efault"

[[claims]]
id = "c10"
text = "A path longer than the path limit is refused as too long"
check = "test crates/belljar-linux/tests/answers.rs::a_path_longer_than_path_max_is_enametoolong"

[[claims]]
id = "c11"
text = "Writes to standard output and standard error are forwarded to the host, and an unknown call is forwarded by its number"
check = "test crates/belljar-linux/tests/answers.rs::the_host_gets_writes_to_standard_streams_exit_and_every_unknown_call"

[[claims]]
id = "c12"
text = "A symlink inside the image is followed to its file"
check = "test crates/belljar-linux/tests/answers.rs::a_link_inside_the_image_is_followed_and_one_leaving_it_is_enoent"

[[claims]]
id = "c13"
text = "A file of the image reads as its bytes, and a run's status is the program's"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claims]]
id = "c14"
text = "A damaged image is refused before anything runs"
check = "test crates/belljar-hvf/tests/hypervisor.rs::an_image_with_damaged_structure_is_refused_before_anything_runs"

[[claims]]
id = "c15"
text = "A program that is not a static aarch64 ELF is refused before any mapping"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_program_that_is_not_static_aarch64_is_refused_before_mapping"

[[claims]]
id = "c16"
text = "A program fault ends the run with the fault, and the platform runs the next world"
check = "test crates/belljar-hvf/tests/threads.rs::a_thread_that_faults_ends_the_world_with_the_fault"

[[claims]]
id = "c17"
text = "A missing image is refused with its own code and exit status 2"
check = "test crates/belljar-cli/tests/cli.rs::a_missing_image_is_refused_with_its_code_and_exit_2"

[[claims]]
id = "c18"
text = "A program that is not an executable is refused with exit status 2"
check = "test crates/belljar-cli/tests/cli.rs::a_program_that_is_not_an_executable_is_refused_with_exit_2"

[[claims]]
id = "c19"
text = "The root help shows the run command's usage"
check = "test crates/belljar-cli/tests/cli.rs::help_and_version_exit_0"
+++
# ADR 55nn: Step 4a: a static program reads an image

## Context

[ADR 4bc4](../1-product/4bc4-belljar-product.md) orders the steps: step 4 is "a static program reads a carboy image and writes a carboy layer", done when the 100,000-file read is within 25% of the host. [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md) fixed how step 4 is built (decisions 1, 3, 8, 11, 12, 13) and what it must show (its "What this adds" row). This ADR builds **step 4a**, the reading half: the crates, the kept VM, the image mapped from its file, and the file calls answered in the guest. Step 4b (the ring, and the memory of ADR zyq4 decisions 1, 2, 4, 5, 7) and step 4c (writing a layer, spills, and the remap of decision 4) follow as their own ADRs.

The spikes (`measurements/belljar/`) are the reference, not the product. They ran on one region of memory, forwarded every call except `getpid` to the host, and had no image.

Facts checked on 2026-12-10:
- The host's read of `ws-100000` took 2,106 ms ([ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 8). Each of the read's calls must cost about 50 ns to meet 20 ms: a call that crosses to the host costs 183 ns in a burst (ADR zyq4, decision 2). So the file calls are answered in the guest, not on the host.
- carboy's core crate is `no_std` with no allocation, and it reads an image in place (carboy ADR 0004 (carboy ADR 0004), decision 9). The sentry links it (ADR zyq4, decision 11).
- Both cross targets are installed: `aarch64-unknown-none` (the sentry) and `aarch64-unknown-linux-musl` (the program's target name; the program is linked static with `ld.lld`, as the spikes do, since no musl compiler is installed).

## Decision

### The crates and where each is built

| Crate | Is | Built for |
|---|---|---|
| `belljar` | The core: the `Platform` port, the `World` and `Outcome` types, the errors. Depends on nothing | the host |
| `belljar-linux` | The Linux system-call answers of the sentry, with no hypervisor: the file calls on an image, the fd table, the pointer checks, the read set. `no_std`, depends on carboy's core only | the host (tests) and the guest |
| `belljar-testkit` | A fake `Platform` that fails on demand, and the contract every `Platform` passes; the test programs' build | the host |
| `belljar-hvf` | The Hypervisor.framework adapter: the kept VM, the page tables, the ELF loader, the run loop. Its `build.rs` builds the sentry | the host (Darwin, aarch64); a stub elsewhere |
| `belljar-cli` | The command `belljar run --image PATH [--json] -- PROGRAM [ARGS...]` | the host |
| `belljar-consumer` | No code: tests that use only the library crates | the host |
| `belljar-sentry` | The guest's sentry: the assembly vectors and the Rust entry that calls `belljar-linux`. Outside the workspace, so the host's checks do not build it | `aarch64-unknown-none` |

- **`belljar-sentry` is built by `belljar-hvf`'s `build.rs`:** `cargo build --release --target aarch64-unknown-none` in its own target directory under `OUT_DIR`, then `ld.lld` links the objects with a script, to a flat binary at the sentry's base. The requirement is the rustup target `aarch64-unknown-none`; `build.rs` says so when it is missing, and the error names the command that installs it.
- **The program is a static aarch64 Linux ELF,** built by `belljar-testkit`'s `build.rs` with `clang` and `ld.lld` for the tests and the measurements. The product takes any such program by path; it builds none.
- **The sentry's logic is one crate** (`belljar-linux`), so the tests of its answers run on every system, with a fake guest memory, and the guest binary is glue only.

### The guest's memory

One region of 64 MiB at `0x4000_0000`, mapped with 2 MiB blocks:

| Address | What | Who may touch it |
|---|---|---|
| `0x4000_0000` | The sentry: vectors, code, its stack, its state (fd table, read-set bits) | the sentry (EL1) only |
| `0x4010_0000` | The control block the host writes before a run: the image's address and length, the program's entry, the stack pointer | the sentry, read-only |
| `0x4020_0000` to `0x43FF_FFFF` | The program: its segments, its stack at the top | the program (EL0), and the sentry for pointer checks |

The image is **not in the region.** It is mapped at `0x8000_0000` (`IMAGE_BASE`) from its file, privately, with `mmap(MAP_PRIVATE)` and `hv_vm_map` read-only ([ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 3). Its pages are the page cache's; a world is charged for what it reads only as the hypervisor and the host count it (tuning-1 read probe (in the organisation repository)).

### The sentry answers in the guest

The sentry answers these Linux calls itself, from the image or its own state:

| Call | Answer |
|---|---|
| `openat` | Path lookup by `carboy::resolve` from the folder the descriptor holds (or the root for `AT_FDCWD`), with the read set recorded. Opens a file or a folder. Returns the lowest free descriptor |
| `close` | Frees the descriptor |
| `read` | Bytes of the file from the image's content, at the descriptor's offset (zero-copy from the image, copied into the guest buffer) |
| `lseek` | `SEEK_SET`, `SEEK_CUR`, `SEEK_END` on a file; `ESPIPE` on a folder |
| `getdents64` | The folder's entries in the image's order, from the descriptor's index, in Linux's `linux_dirent64` layout. The inode number is the entry number ([ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 14) |
| `fstat`, `newfstatat` | Linux `struct stat` (128 bytes on aarch64): the entry number as the inode, the mode with its type bits (`S_IFREG`, `S_IFDIR`, `S_IFLNK`) and the permission bits from the image, the size, and the modification time. `AT_SYMLINK_NOFOLLOW` stats a link itself |
| `write` on descriptors 1 and 2 | Forwarded to the host, which keeps the output ([ADR x397](x397-spike-1-the-sentry-runs.md)) |
| `exit_group` | Forwarded; the host ends the run with the status |
| any other call | **Forwarded, and the host refuses the run** with `UnknownCall` (a constant, with the call's number). Nothing answers it with a guess |

- **A call the sentry answers costs no exit.** A forwarded call costs one `hvc`, which spike 1 measured at 729 ns; the ring that makes it cheaper is step 4b (ADR zyq4, decision 2).
- **Pointers from the program are checked** against the region and the image before any read or write. An address outside them gives `EFAULT`. A path is read at most `PATH_MAX` bytes, up to its NUL, and a path that is not terminated in that length gives `ENAMETOOLONG`.
- **A symlink whose target leaves the image** gives `ENOENT`. There is no other zone in 4a to resolve it against (ADR zyq4, decision 13); step 4c or a later ADR gives the other zones and their errors.
- **The read set** is carboy's `ReadSet`, with its bits and miss slots in the sentry's own state. Each open, read, `stat`, lookup and listing is recorded, and a lookup that finds nothing is a miss (ADR zyq4, decision 12). The host gets the set back with the run's result. A set too small for the image is reported incomplete, never complete.
- **The sentry opens the image once** with `Image::open` (the header check), at its first call. The host has already verified the whole image.

### The host

- **Before mapping,** the host opens the image with `carboy-fs`'s `MappedImage::open`, which verifies it. A damaged image is refused with a `Damaged` error that names what failed, and nothing is mapped (ADR zyq4, decision 11).
- **The kept VM** ([ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 1): the adapter creates one VM per process and keeps it. A world resets the vCPU and the page tables, and maps its image and its program. Step 4a measures a world's start; the reset's 1.2 µs and the pool are step 4b and step 7.
- **Hypervisor.framework allows one VM per process.** So `belljar-cli` runs one world per process in 4a.
- **The run result** is a value: the status, the output bytes, the exits, the read set's count and whether it is incomplete, and the guest's own clock: the ticks between the program's first and last instruction, read by the program with `cntvct_el0`, which the sentry allows at EL0. Its frequency is `cntfrq_el0`.
- **Failures are typed:** `Damaged`, `NotStaticAarch64`, `SegmentOutside`, `UnknownCall { nr }`, `GuestFault { kind, esr, elr, far }`, `Hypervisor { call, code }`. Matched by variant (the coding style's rule), never by text.

### The command and its schema

`belljar run --image PATH [--json] -- PROGRAM [ARGS...]`: prints the output (standard output of the program), then the status, or with `--json` a `{status, output_bytes, exits, read_set, elapsed_ticks, ...}` object, validated against a schema from `belljar schema`. Exit codes follow the coding style: 0 done, the program's failure is its status (exit 0 for the run, with the program's status in the result), 1 for a failure outside the request (the hypervisor, the disk), 2 for a request that is wrong (a damaged image, a program that is not a static aarch64 ELF, an unknown call). The command's `--help` states the input format and names `schema`.

4a's `schema` covers the `run` output and its errors only. The whole document (every command, every input) comes with the command's later steps.

### Tests

- **`belljar-linux` on the host, with a fake guest memory:** every call answered, with its errno for each refusal; the pointer checks at each boundary; `getdents64`'s layout, against a snapshot; `struct stat` against the aarch64 layout; a fuzz target for the path parser and the `getdents` buffer writer, since both take untrusted input. The fake memory is in `belljar-testkit`.
- **`belljar-testkit`'s contract,** passed by the fake `Platform` and by `belljar-hvf`: a run of the same program gives the same output, status and read set; a fault gives `GuestFault`; a forwarded unknown call gives `UnknownCall`.
- **`belljar-hvf`, on the developer's Mac** (the local 5-minute group, since it needs the hypervisor): the test programs (built by `belljar-testkit`) read a small image and print what they read; an image with one byte flipped is refused on the host.
- **`belljar-consumer`:** a caller uses the library crates only, runs a program in a world, reads the output and the read set.
- **Security:** a program cannot read or write outside its region and the image; a call it makes that is not answered does not reach the host's files (there are none in 4a).

### Criteria

Measured with ledgerbook on the Apple M5 Pro, against the images of carboy's step 1 (`/tmp/carboy-step-1/ws-100000.img`, made by the same `pack` command):

| Measure | Gate |
|---|---|
| A whole read of `ws-100000` in a world, by path (the guest's `cntvct` ticks, median of 10 after a warm-up) | at most 20 ms |
| A 64 MiB image mapped and read in full: the footprint added (`phys_footprint`) | under 1 MiB |
| A damaged image (one byte flipped in its data) | refused on the host, with `Damaged`, before any mapping |
| A world's start to its first instruction (reported, not gated) | recorded against spike 1's 119 ms and ampoule's microVM's 251 ms |

Every test in the Tests section passes; the local 5-minute group runs the Mac's tests.

### What is not verified

- **Hypervisor.framework** runs on this Mac only. KVM and WHP are step 6 (ADR 4bc4).
- **Linux and Windows** are built and linted with `crosscheck`; their behaviour is not verified.
- **Programs other than the test programs:** `git`, `cargo` and a harness are steps 5 and 6.
- **Writing and spills** are step 4c.

## Consequences

**Positive**
- The file calls are answered where the guest runs: the read's cost is the sentry's work, not an exit per call.
- The sentry's logic is one `no_std` crate, tested on every system with fake memory, and the guest binary is glue.
- The image is mapped from its file, so a read adds no footprint of its own.

**Negative**
- The guest binary needs the `aarch64-unknown-none` target, installed with rustup, and a nested cargo build from `build.rs`. A build takes longer.
- `belljar-sentry` sits outside the workspace, so the workspace's checks do not build it. `crosscheck` and the step 4 checks must build it by name, and the ADR says so.
- One VM per process in 4a: `belljar-cli` runs one world per process until the pool (step 7).

## Alternatives considered

- **Forward the file calls to the host, as the spikes did.** Simple, and the host reads the image with carboy-fs. Each call then costs an exit at 183 to 729 ns, so `ws-100000` takes about 0.2 s, ten times the gate. Rejected by the numbers.
- **Write the sentry's file logic in assembly with a precomputed table.** No Rust in the guest, but it duplicates carboy's format in belljar, against ADR zyq4, decision 11. Rejected.
- **Answer unknown calls with `ENOSYS`.** Programs would run and fail later with a wrong result, which is a silent failure. Rejected: the run fails loudly with `UnknownCall`.
- **Put the image in the region's memory.** It would be copied per world and charged twice, against ADR zyq4, decision 3. Rejected.
- **Build `belljar-sentry` in the workspace with a host-only default.** Works, but `cargo test --workspace` would then depend on a target's linker. Rejected: a separate manifest, built by the adapter's `build.rs`.
