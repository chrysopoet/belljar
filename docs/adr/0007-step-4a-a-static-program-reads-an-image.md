---
number: 0007
title: "Step 4a: a static program reads a carboy image in a world: the sentry answers the file calls in the guest, the image is mapped from its file, and the crates of the process VM"
type: piece
status: Approved
date: 2026-12-10
amends: []
needs: [0001, 0004, 0006]
---
# ADR 0007: Step 4a: a static program reads a carboy image in a world: the sentry answers the file calls in the guest, the image is mapped from its file, and the crates of the process VM

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options.

## Context

[ADR 0001](0001-belljar-product.md) orders the steps: step 4 is "a static program reads a carboy image and writes a carboy layer", done when the 100,000-file read is within 25% of the host. [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) fixed how step 4 is built (decisions 1, 3, 8, 11, 12, 13) and what it must show (its "What this adds" row). This ADR builds **step 4a**, the reading half: the crates, the kept VM, the image mapped from its file, and the file calls answered in the guest. Step 4b (the ring, and the memory of ADR 0004 decisions 1, 2, 4, 5, 7) and step 4c (writing a layer, spills, and the remap of decision 4) follow as their own ADRs.

The spikes (`measurements/belljar/`) are the reference, not the product. They ran on one region of memory, forwarded every call except `getpid` to the host, and had no image.

Facts checked on 2026-12-10:
- The host's read of `ws-100000` took 2,106 ms ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 8). Each of the read's calls must cost about 50 ns to meet 20 ms: a call that crosses to the host costs 183 ns in a burst (ADR 0004, decision 2). So the file calls are answered in the guest, not on the host.
- carboy's core crate is `no_std` with no allocation, and it reads an image in place (carboy ADR 0004 (carboy ADR 0004), decision 9). The sentry links it (ADR 0004, decision 11).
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

The image is **not in the region.** It is mapped at `0x8000_0000` (`IMAGE_BASE`) from its file, privately, with `mmap(MAP_PRIVATE)` and `hv_vm_map` read-only ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 3). Its pages are the page cache's; a world is charged for what it reads only as the hypervisor and the host count it (tuning-1 read probe (in the organisation repository)).

### The sentry answers in the guest

The sentry answers these Linux calls itself, from the image or its own state:

| Call | Answer |
|---|---|
| `openat` | Path lookup by `carboy::resolve` from the folder the descriptor holds (or the root for `AT_FDCWD`), with the read set recorded. Opens a file or a folder. Returns the lowest free descriptor |
| `close` | Frees the descriptor |
| `read` | Bytes of the file from the image's content, at the descriptor's offset (zero-copy from the image, copied into the guest buffer) |
| `lseek` | `SEEK_SET`, `SEEK_CUR`, `SEEK_END` on a file; `ESPIPE` on a folder |
| `getdents64` | The folder's entries in the image's order, from the descriptor's index, in Linux's `linux_dirent64` layout. The inode number is the entry number ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 14) |
| `fstat`, `newfstatat` | Linux `struct stat` (128 bytes on aarch64): the entry number as the inode, the mode with its type bits (`S_IFREG`, `S_IFDIR`, `S_IFLNK`) and the permission bits from the image, the size, and the modification time. `AT_SYMLINK_NOFOLLOW` stats a link itself |
| `write` on descriptors 1 and 2 | Forwarded to the host, which keeps the output ([ADR 0002](0002-spike-1-the-sentry-runs.md)) |
| `exit_group` | Forwarded; the host ends the run with the status |
| any other call | **Forwarded, and the host refuses the run** with `UnknownCall` (a constant, with the call's number). Nothing answers it with a guess |

- **A call the sentry answers costs no exit.** A forwarded call costs one `hvc`, which spike 1 measured at 729 ns; the ring that makes it cheaper is step 4b (ADR 0004, decision 2).
- **Pointers from the program are checked** against the region and the image before any read or write. An address outside them gives `EFAULT`. A path is read at most `PATH_MAX` bytes, up to its NUL, and a path that is not terminated in that length gives `ENAMETOOLONG`.
- **A symlink whose target leaves the image** gives `ENOENT`. There is no other zone in 4a to resolve it against (ADR 0004, decision 13); step 4c or a later ADR gives the other zones and their errors.
- **The read set** is carboy's `ReadSet`, with its bits and miss slots in the sentry's own state. Each open, read, `stat`, lookup and listing is recorded, and a lookup that finds nothing is a miss (ADR 0004, decision 12). The host gets the set back with the run's result. A set too small for the image is reported incomplete, never complete.
- **The sentry opens the image once** with `Image::open` (the header check), at its first call. The host has already verified the whole image.

### The host

- **Before mapping,** the host opens the image with `carboy-fs`'s `MappedImage::open`, which verifies it. A damaged image is refused with a `Damaged` error that names what failed, and nothing is mapped (ADR 0004, decision 11).
- **The kept VM** ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 1): the adapter creates one VM per process and keeps it. A world resets the vCPU and the page tables, and maps its image and its program. Step 4a measures a world's start; the reset's 1.2 µs and the pool are step 4b and step 7.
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

- **Hypervisor.framework** runs on this Mac only. KVM and WHP are step 6 (ADR 0001).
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
- **Write the sentry's file logic in assembly with a precomputed table.** No Rust in the guest, but it duplicates carboy's format in belljar, against ADR 0004, decision 11. Rejected.
- **Answer unknown calls with `ENOSYS`.** Programs would run and fail later with a wrong result, which is a silent failure. Rejected: the run fails loudly with `UnknownCall`.
- **Put the image in the region's memory.** It would be copied per world and charged twice, against ADR 0004, decision 3. Rejected.
- **Build `belljar-sentry` in the workspace with a host-only default.** Works, but `cargo test --workspace` would then depend on a target's linker. Rejected: a separate manifest, built by the adapter's `build.rs`.

## Open questions

None. Each question this step raised is decided above: the sentry's language and build (Decision, the crates), the calls answered in the guest and the rule for an unknown call (the table), the symlink that leaves the image (`ENOENT` until a zone exists), and the read set's shape (carboy's `ReadSet`).
