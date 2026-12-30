# belljar Linux Compatibility & Conformance Boundaries

This document records the verified Linux aarch64 syscall and filesystem compatibility surface of
`belljar`, the pinned upstream conformance baselines (LTP and gVisor), the resolved Go `cmd/gofmt`
build-digest investigation, the 20-repository real-world OSS gauntlet run through `ampoule`, and
the explicit kernel and userland features that `belljar` intentionally does not emulate.

Verified on macOS on Apple silicon (`aarch64` host and guest). Linux and Windows hosts are not
verified.

Related documents: [README](../README.md), [Threat Model](threat-model.md),
[in-world Unix sockets ADR](adr/2026-12-27-143739-em46-pathname-unix-streams-within-a-world.md),
and [hardening ADR](adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md).

## 1. Supported Linux aarch64 Surface

`belljar` executes unmodified static and dynamically linked aarch64 Linux binaries inside an
Apple Hypervisor.framework VM without booting a guest kernel. The in-VM EL1 sentry
(`belljar-linux` / `belljar-sentry`) implements the Linux aarch64 ABI needed by real compilers,
linkers, package managers, and test runners:

- **Filesystems & descriptors:** read-only snapshot image + copy-on-write layer overlay,
  `*at` syscalls with Linux aarch64 flag encodings (`O_DIRECTORY = 0o40000`, `O_NOFOLLOW = 0o100000`,
  `O_DIRECT = 0o200000`), absolute-path `*at` handling ignoring invalid/non-directory `dirfd`,
  `unlinkat` dot/flag validation, unlinked open regular files (kept readable/writable/seekable
  until the last fd closes), `truncate` / `ftruncate`, `preadv` / `pwritev2`, `flock` / `fcntl`
  advisory locks, `statx` / `newfstatat`, `getdents64`, `inotify`, `eventfd2`, pipes, and
  synthetic `/proc/self/*` + `/dev/{null,zero,urandom}`.
- **Virtual memory & signals:** hardware-enforced stage-1 W^X and `mprotect` protections,
  `/dev/zero` mappings, page-aligned `MAP_SHARED` file mappings (`mmap` / `MAP_FIXED` / `munmap` /
  `msync` / `mremap`), synchronous `SIGSEGV` delivery to guest signal handlers (enabling Go
  nil-dereference `recover()` and LTP `mprotect02`), and guard pages.
- **Processes, threads & scheduling:** `clone` / `fork` / `vfork`, `execve` / `execveat`,
  `wait4` / `waitid`, `futex`, `epoll_*`, `ppoll` / `pselect6`, `nanosleep` / `clock_nanosleep`,
  and `sigaltstack` / `rt_sigaction` / `rt_sigprocmask` / `rt_sigreturn`.
- **In-world IPC & networking:** `socketpair`, pathname `AF_UNIX` stream sockets,
  `sendmsg` / `recvmsg` (without ancillary fd passing), and in-guest loopback TCP
  (`AF_INET` / `AF_INET6` on `127.0.0.0/8`, `0.0.0.0`, `::1`, `::`, `::ffff:127.x.x.x`) with
  `bind` (including ephemeral port `0`), `listen`, `accept` / `accept4`, `connect`,
  `getsockname` / `getpeername`, and dual-stack `IPV6_V6ONLY` support. Non-loopback connections
  remain closed unless explicitly opened through the host `Boundary` port.

## 2. Pinned Conformance Baselines

Conformance cases were compiled for Linux aarch64 and compared directly against native Linux
aarch64 reference transcripts. Regression tests for every fix landed during this baseline live in
[`crates/belljar-linux/tests/conformance_fixes.rs`](../crates/belljar-linux/tests/conformance_fixes.rs).

### 2.1 LTP Syscall Baseline

- **Pinned commit:** `d65d0c1f5ba816632b85098d7b385cd64b0d8503` (LTP `20260930`).
- **Scope:** 54 syscall test binaries covering `close`, `dup`/`dup3`, `epoll_create1`,
  `eventfd2`, `fcntl`, `ftruncate`, `getcwd`, `getuid`, `lseek`, `mkdirat`, `mmap`, `mprotect`,
  `openat`, `pipe2`, `pread`/`pwrite`, `read`/`write`, `symlinkat`, `uname`, and `unlinkat`,
  run under a minimal PID-1 reaper wrapper so LTP tests execute as PID 2 (matching standard Linux).
- **Result:** **51 of 54** cases match ARM64 Linux reference transcripts (`50` cases with
  `TPASS` and `0` failures/broken/warnings, plus `fcntl01` matching the reference `exit 0`
  transcript verbatim).
- **Remaining 3 documented boundaries:**
  - `mmap01` — tests `MAP_SHARED` file visibility across a `fork()` child; `belljar`'s
    copy-on-write layer flushes `MAP_SHARED` pages to the layer on `msync`/`munmap`/exit rather
    than live-sharing writable file mappings across processes.
  - `mmap04` — requests `MAP_SHARED | MAP_ANONYMOUS` (`flags = 0x21`), which returns `-ENOSYS`.
  - `pipe2_01` — passes `O_DIRECT` (`0o200000`) for Linux packet-mode pipes, which returns
    `-EINVAL` (stream pipes pass all 4 subcases).

### 2.2 gVisor Syscall Baseline

- **Pinned commit:** `75fbf8ead96c69c70d3c960fff48158868ee977f`.
- **Scope:** 18 standalone aarch64 GoogleTest syscall suites compared against ARM64 Linux
  reference transcripts.
- **Result:** 10 suites run to completion (`139` test cases passed, `5` skipped, `36` failed on
  documented boundaries such as single-user uid 0 permission checks, hard-link inode identity, and
  `O_PATH`):
  - `uname_test` (2/2 passed, 2 skipped — exact match with Linux reference)
  - `chdir_test` (3 passed, 1 failed), `dup_test` (9 passed, 1 failed, 1 skipped),
    `eventfd_test` (8 passed, 1 failed, 2 skipped), `mkdir_test` (5 passed, 2 failed),
    `open_test` (29 passed, 14 failed), `read_test` (6 passed, 2 failed),
    `symlink_test` (27 passed, 6 failed), `unlink_test` (20 passed, 3 failed),
    `write_test` (30 passed, 6 failed).
- **8 suites halted on documented unsupported subsystems / multi-thread timing harnesses:**
  - `epoll_test` — requires `signalfd4` (aarch64 syscall `74`, unsupported).
  - `lseek_test`, `stat_test` — require `memfd_create` (aarch64 syscall `279`, unsupported).
  - `clock_gettime_test`, `fcntl_test`, `pipe_test`, `rename_test`, `truncate_test` — timed out in
    multi-threaded / blocking-lock / timer harness cases (core single-process behavior for `fcntl`,
    `lseek`, `ftruncate`, and `pipe2` is verified by the LTP baseline above).

### 2.3 Go `cmd/gofmt` Digest Divergence (Resolved)

Earlier `ampoule` target-receipts runs observed a Go `cmd/gofmt` build-output digest divergence
inside `belljar` compared to native Linux/macOS toolchains.

- **Root cause:** `belljar-linux/src/shared.rs` flushed and tracked `MAP_SHARED` file mappings at
  exact byte lengths rather than rounding up to 4 KiB page boundaries during `munmap`,
  `mmap(MAP_FIXED)`, `msync`, and `mremap`. When Go's linker (`cmd/link`) wrote its output binary
  via `MAP_SHARED` and unmapped a sub-page tail, trailing bytes could be lost or left stale in the
  copy-on-write layer.
- **Fix:** Aligned `MAP_SHARED` span tracking, splitting, and flushing to page granularity and
  retained unlinked `MAP_SHARED` backing buffers until unmap (`crates/belljar-linux/src/shared.rs`).
- **Verification:** Rebuilding `cmd/gofmt` (`go@1.27.4`) produces bit-for-bit identical SHA-256
  receipts across macOS host, ARM64 Docker Linux, and `belljar`:
  - `deps`: `6da01e1e...`
  - `normal`: `a4d419d2...`
  - `changed`: `d397fd3d...`

## 3. 20-Repository Real-World OSS Gauntlet (via `ampoule`)

Twenty real-world open-source repositories (5 Rust, 5 Go, 5 Node/TypeScript, 5 Python) were built
and tested inside `ampoule` using `belljar` on Apple silicon macOS. A run counts as **PASS** only
when `ampoule` exits `0` AND reports a strict guest `ampoule: exit code 0;` line.

**Overall result: 18 / 20 PASS (90%)** — Rust 5/5, Node/TS 5/5, Python 5/5, Go 3/5.

| # | Ecosystem | Repository | Pinned Commit | Result | Peak RAM | Notes & Test Summary |
|---|---|---|---|---|---:|---|
| 1 | Rust | `dtolnay/thiserror` | `9955b4104f6e` | **PASS** | 869.6 MiB | `cargo test` (proc-macros + `build.rs`; 31 passed, 1 upstream ignored) |
| 2 | Rust | `dtolnay/anyhow` | `cc48547d550d` | **PASS** | 824.6 MiB | `cargo test` (`build.rs`; 63 passed) |
| 3 | Rust | `dtolnay/quote` | `ce5be8628e87` | **PASS** | 852.0 MiB | `cargo test` (proc-macro crate; 63 passed, 1 upstream ignored) |
| 4 | Rust | `serde-rs/json` | `718f0a6065a2` | **PASS** | 1046.3 MiB | `cargo test` (`serde_derive` + `build.rs` + loopback TCP `TcpListener`; 246 passed) |
| 5 | Rust | `BurntSushi/ripgrep` | `496a9db8afad` | **PASS** | 1088.8 MiB | `cargo test` (proc-macros + subprocesses + non-UTF-8 `/tmp` fixture; 504 passed) |
| 6 | Node/TS | `unjs/defu` | `82632b66f591` | **PASS** | 696.5 MiB | `npm install --legacy-peer-deps --ignore-scripts && npx tsc --noEmit && npx vitest run` (2 files, 23 passed) |
| 7 | Node/TS | `unjs/ufo` | `f06c800d0c59` | **PASS** | 1135.3 MiB | `npm install --legacy-peer-deps --ignore-scripts && npx tsc --noEmit && npx vitest run` (13 files, 489 passed) |
| 8 | Node/TS | `unjs/ohash` | `764b0a320330` | **PASS** | 938.3 MiB | `npm install --ignore-scripts && npm run build && npx tsc --noEmit && npx vitest run` (5 files, 90 passed) |
| 9 | Node/TS | `unjs/pathe` | `bc7477a01f0b` | **PASS** | 1856.2 MiB | `memory_mib = 3072`; `vitest` (4 files, 467 passed, 8 upstream skipped, 8 todo) |
| 10 | Node/TS | `unjs/destr` | `541b6f9aeada` | **PASS** | 976.8 MiB | `vitest` (1 file, 22 passed) |
| 11 | Python | `pallets/markupsafe` | `4e111271b149` | **PASS** | 244.3 MiB | `pip install -q pytest . && pytest -q` (39 passed, 41 C-speedup skipped — no `gcc` in minimal userland) |
| 12 | Python | `pytest-dev/pluggy` | `faab68002b57` | **PASS** | 231.5 MiB | `pip install -q pytest -e . && pytest -q` (229 passed) |
| 13 | Python | `pypa/packaging` | `2903858e691f` | **PASS** | 508.5 MiB | `pip install -q pytest pretend hypothesis tomli_w -e . && pytest -q` (64,264 passed, 446 upstream deselected) |
| 14 | Python | `pallets/itsdangerous` | `672971d66a2e` | **PASS** | 212.7 MiB | `pip install -q pytest freezegun -e . && pytest -q` (297 passed) |
| 15 | Python | `pallets/jinja` | `b09c8735acaa` | **PASS** | 235.7 MiB | `pip install -q pytest trio -e . && pytest -q` (911 passed; exercises `trio` async I/O + `MarkupSafe`) |
| 16 | Go | `google/go-cmp` | `d48f6b5daa4a` | **PASS** | 544.0 MiB | `go test ./...` (5 packages ok; exercises synchronous `SIGSEGV` nil-deref `recover()`) |
| 17 | Go | `go-yaml/yaml` | `944c86a7d293` | **PASS** | 607.9 MiB | `go test -mod=mod ./...` (`gopkg.in/yaml.v3` ok; exercises `0555` Go mod cache cleanup) |
| 18 | Go | `go-chi/chi` | `7a71d40988a6` | **PASS** | 550.7 MiB | `go test ./...` (2 packages ok; exercises 100 concurrent in-guest loopback TCP HTTP connections via `httptest`) |
| 19 | Go | `stretchr/testify` | `87a7b9d57689` | **FAIL** | 510.9 MiB | 1 subtest (`TestFailfastSuiteFailFastOn`) runs `go test -race`: `ThreadSanitizer: unsupported VMA range (Found 39 - Supported 48)` — documented 39-bit VA boundary |
| 20 | Go | `spf13/cobra` | `7e347144575b` | **FAIL** | 550.9 MiB | 1 test (`TestFailGenFishCompletionFile`) expects `chmod 0400` write denial (`cobra/doc` passes) — documented single-user uid 0 boundary |

*Additional userland observation:* `pallets/click` (`fb0a8e1a6283`) was also exercised during
diagnostics and passed `2,675 / 2,699` tests under default `pytest -q` (263.1 MiB peak RAM), with
all 24 failures in `test_echo_via_pager.py` caused solely by the minimal `ampoule` userland
(`userland@2026.12.22`) omitting `/usr/bin/less` rather than a `belljar` syscall or filesystem gap.

## 4. Explicit Compatibility Boundaries & Unsupported Features

`belljar` is a deterministic, single-tenant process sandbox rather than a general-purpose Linux
kernel. Unimplemented system calls fail fast (`ENOSYS` or run termination) rather than being
silently guessed. Callers should expect the following explicit boundaries:

1. **Single-user root identity (`uid 0`, `gid 0`):** Guest processes run as a single user without
   POSIX DAC enforcement. Operations that expect `EACCES` on a `chmod 0400` file or `chmod 0500`
   directory (for example `spf13/cobra`'s `TestFailGenFishCompletionFile`) succeed as uid 0.
2. **PID 1 semantics:** The initial guest program runs as PID 1 unless wrapped in a minimal reaper.
   Multi-process harnesses that assume PID > 1 (such as LTP's `tst_test` framework) should launch
   under a tiny init wrapper.
3. **39-bit guest virtual address space:** The EL1 stage-1 page table uses a 39-bit VA range
   (`T0SZ = 25`), which is incompatible with runtimes that hard-require 48-bit VA shadow memory,
   notably Go's `-race` detector (`ThreadSanitizer` requires 48-bit VA).
4. **Copy-on-write layer & `MAP_SHARED` semantics:**
   - Hard links in the copy-on-write layer use path-based copy semantics rather than shared mutable
     inodes across paths.
   - `MAP_SHARED` file mappings flush dirty pages to the layer on `msync`, `munmap`, or process
     exit, and are not live-coherent across concurrent `fork()` processes.
   - `MAP_SHARED | MAP_ANONYMOUS` is not supported (`-ENOSYS`).
5. **Fixed in-VM resource ceilings:** The sentry uses bounded static tables to keep VM memory
   predictable and safe: up to **64** live processes/threads, **1,024** open file descriptors per
   process, **511** active pipes, **64** host boundary / listening sockets, and **256** local
   socket peer endpoints (**128** concurrent full-duplex in-guest TCP or Unix stream connections).
6. **Synchronous `SIGSEGV` delivery:** Page-fault `SIGSEGV` is delivered when the guest installs a
   signal handler (such as Go's runtime fault handler or LTP `mprotect02`); unhandled hardware
   faults terminate the world cleanly.
7. **Unsupported Linux kernel subsystems:**
   - `io_uring`, `pidfd_*`, `signalfd4`, `timerfd_*`, `memfd_create`, `userfaultfd`, `seccomp`,
     `bpf`, `ptrace`, `perf_event_open`, and `O_DIRECT` packet-mode pipes.
   - Linux namespaces (`unshare` returns `-EPERM`), `cgroups`, `mount` / `pivot_root`, `chroot`,
     `sethostname` / `setdomainname` (`-EPERM`), and kernel modules / device drivers.
   - `SCM_RIGHTS` file-descriptor passing over `AF_UNIX`, raw/packet/netlink sockets, and UDP
     sockets.
   - Ambient outbound network access (blocked by default; explicit host-mediated TCP/egress uses
     `belljar`'s `Boundary` port).
8. **Host path portability (`ampoule` integration):** When exporting guest writes back to macOS
   host directories, workspace paths under `/work` and explicit grants must be valid UTF-8.
   Ephemeral non-UTF-8 scratch paths created under root `/tmp` are skipped on export rather than
   failing a passing run.
