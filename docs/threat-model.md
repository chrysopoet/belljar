# poet-vm Threat Model

This document describes the trust boundaries, protected assets, adversary capabilities, concrete
mitigations, verification coverage, and residual risks for `poet-vm` on Apple silicon macOS.
Design choices are recorded in [security hardening ADR](adr/security-hardening.md)
and [process VM architecture ADR](adr/process-vm-architecture.md).

## 1. Architecture and trust boundaries

`poet-vm` isolates untrusted aarch64 Linux user programs inside a hardware virtual machine without
booting a guest Linux kernel. Four distinct trust boundaries separate untrusted guest code from the
host machine:

```text
+-------------------------------------------------------------------------+
| Host OS (macOS / Apple silicon)                                         |
|  +-------------------------------------------------------------------+  |
|  | Untrusted caller / host app (no hypervisor entitlement needed)    |  |
|  +------------------------------+------------------------------------+  |
|                                 | Framed stdio IPC (protocol 1)         |
|  === Boundary 1: macOS App Sandbox (com.apple.security.app-sandbox) === |
|  +------------------------------v------------------------------------+  |
|  | poet-vm-runner (HvfPlatform + Hypervisor.framework)               |  |
|  |  - Holds com.apple.security.hypervisor + app-sandbox by default   |  |
|  |  - Only reads/writes paths explicitly granted via SandboxGrants   |  |
|  +------------------------------+------------------------------------+  |
|                                 | Hypervisor.framework (stage-2 MMU)    |
|  === Boundary 2: Hardware VM + ring/hypercall validation ============== |
|  +------------------------------v------------------------------------+  |
|  | EL1 poet-vm-sentry (no_std, in-VM syscall handler)                |  |
|  |  - Owns guest stage-1 page tables, pool allocator, layer writes   |  |
|  |  - Maps image read-only; keeps layer/pipes/tables EL1-only        |  |
|  +------------------------------+------------------------------------+  |
|                                 | SVC / ARMv8-A stage-1 MMU (AP/UXN)    |
|  === Boundary 3: EL0 / EL1 privilege split & hardware page tables ===== |
|  +------------------------------v------------------------------------+  |
|  | EL0 untrusted aarch64 Linux guest program                         |  |
|  +-------------------------------------------------------------------+  |
+-------------------------------------------------------------------------+
```

Boundary 4 is the **untrusted artifact ingestion boundary**: snapshot images (`poet-vm-image`),
copy-on-write layers (`poet-vm-layer`), warm snapshots (`poet-vm-hvf`), ELF binaries
(`poet-vm-linux::elf`), and guest-to-host ring buffers (`poet-vm-ring`) are all treated as
untrusted byte streams validated before use.

## 2. Protected assets

1. **Host filesystem and user data** outside paths explicitly passed and granted to a run.
2. **Host network and IPC surfaces** — guests have no host network stack and no ambient access to
   host Unix sockets unless the caller explicitly attaches a boundary port.
3. **Host process memory and credentials** — especially the embedding application's memory when
   `poet-vm` is accessed through `poet-vm-runner` (`HelperPlatform`).
4. **Sealed snapshot images** — mapped read-only so guest mutations cannot alter the source image
   or leak into sibling worlds sharing the same image.
5. **EL1 sentry integrity and isolation between guest processes** — guest page tables, pool state,
   layer buffers, process tables, and control blocks remain EL1-only (`AP_EL0 = 0`, `PXN`/`UXN`
   applied as appropriate).

## 3. Adversary model

`poet-vm` assumes an adversary can control:

- **Arbitrary EL0 machine code** executed inside the guest, including arbitrary aarch64
  instructions, malformed syscall numbers/arguments, out-of-bounds or unmapped pointers,
  self-modifying code, thread creation, `fork`/`execve`, signals, and `mmap`/`mprotect`/`mremap`.
- **Untrusted input artifacts** supplied to parsers: truncated, misaligned, cyclic, or
  integer-overflowing ELF binaries, snapshot images, layer files, and shared ring descriptors.
- **Compromise of a guest process or bug in EL1/HvfPlatform**: defense-in-depth assumes that even
  if a bug were found in the VM or host runner, the macOS App Sandbox should limit filesystem and
  network blast radius to the explicitly granted paths.

## 4. Mitigations

### 4.1 Hardware VM isolation (Boundary 2)

- Each world runs on Apple `Hypervisor.framework` with hardware stage-2 address translation.
- Only guest physical ranges required for the run (sentry block, guest pool, read-only image,
  EL1-only layer) are mapped into the VM.
- Unsupported syscalls and unrecoverable EL0 faults terminate the run deterministically with
  structured `poet_vm::Error` variants (`UnknownCall`, `GuestFault`, `OutOfMemory`) rather than
  forwarding unhandled operations to the host OS.

### 4.2 EL0/EL1 memory protections and guard pages (Boundary 3)

- **Default non-executable mappings (`UXN`)**: anonymous mappings (`mmap`), `brk`, and stacks are
  mapped non-executable unless `PROT_EXEC` is requested. Executing from heap or stack triggers a
  hardware instruction abort (`GuestFault`).
- **ELF segment protections and W^X**: `PT_LOAD` segment permissions (`PF_R`, `PF_W`, `PF_X`) are
  propagated from `poet-vm-linux::elf` through `HvfPlatform` into `poet-vm-sentry`. Writing to
  `.rodata`, `.text`, or `PROT_READ` anonymous mappings triggers a hardware permission fault.
  W^X transitions (`PROT_READ|PROT_WRITE` -> `PROT_READ|PROT_EXEC`) synchronize instruction caches
  and revoke write permission (`AP_RO | PROT_RO`).
- **Guard pages and stack bounds**:
  - Addresses below `0x10000` remain unmapped guard pages (`GUARD`) in the first block's level 3
    table.
  - `mprotect(..., PROT_NONE)` marks level 2/3 descriptors invalid with `GUARD`, preserving backing
    data for subsequent `mprotect(..., PROT_READ|PROT_WRITE)` while faulting any EL0 access and
    returning `-EFAULT` on syscall buffer reads/writes.
  - Thread stacks guarded with a `PROT_NONE` page fault immediately on overflow; touches below the
    8 MiB main stack window fault in the unmapped gap above `WINDOW.1`.
- **Non-executable signal delivery**: `rt_sigreturn` executes from a dedicated read-only,
  EL0-executable trampoline page (`SIGRETURN_VA`) in `SENTRY_AREA`, keeping main and alternate
  signal stacks strictly non-executable.
- **Syscall pointer validation**: `poet-vm-linux` checks `prot_at` before reading from or writing
  to guest buffers in EL1, returning `-EFAULT` for unmapped, `PROT_NONE`, or read-only write
  targets.

### 4.3 Untrusted parser hardening and continuous fuzzing (Boundary 4)

- Dedicated `cargo-fuzz` / libFuzzer targets live in [`fuzz/`](../fuzz/) covering:
  - `fuzz_syscall_decoding`: arbitrary syscall numbers, arguments, and memory layouts against
    `poet-vm-linux::Sentry`.
  - `fuzz_elf_loading`: arbitrary ELF headers, program headers, and interpreter paths in
    `poet-vm-linux::elf::plan`.
  - `fuzz_image_parsing`: arbitrary snapshot images, shared/base headers, and layer blobs in
    `poet-vm-image` and `poet-vm-layer`.
  - `fuzz_ring_memory`: arbitrary guest-shared ring head/tail/entry descriptors in `poet-vm-ring`.
- Deterministic, seeded fuzz regression tests run under `cargo test` on stable Rust without nightly
  toolchains (`poet-vm-linux::tests/fuzz_surfaces.rs`, `poet-vm-image::tests/fuzz_image.rs`,
  `poet-vm-ring::tests/fuzz_ring.rs`).

### 4.4 Default macOS App Sandbox confinement on `poet-vm-runner` (Boundary 1)

- `poet-vm-runner` embeds a `__TEXT,__info_plist` section (`CFBundleIdentifier =
  org.chrysopoet.poet-vm.runner`) at build time on macOS so standalone executables run cleanly
  under macOS App Sandbox.
- Default signing helpers (`entitlement::stage_signed_copy`, `entitlement::codesign_hypervisor`)
  apply both `com.apple.security.app-sandbox` and `com.apple.security.hypervisor` with **no**
  broad filesystem or network exceptions.
- Callers that need access to images, layers, or snapshots outside the helper's directory pass
  explicit, narrow paths via `SandboxGrants` (`stage_signed_copy_with_grants` /
  `codesign_sandboxed`), which canonicalize paths and emit
  `com.apple.security.temporary-exception.files.absolute-path.{read-only,read-write}` entries.
- At startup on `aarch64-apple-darwin`, `poet-vm-runner` queries `Security.framework` for both
  `com.apple.security.hypervisor` and `com.apple.security.app-sandbox`, exiting with code `5`
  (`RunnerError::MissingEntitlement`) if either is absent. Opting out requires passing
  `--allow-unsandboxed` explicitly.

## 5. Non-goals, assumptions, and residual risks

- **Microarchitectural side channels**: `poet-vm` does not mitigate speculative execution, cache
  timing, or shared-core side channels between untrusted guests and host processes on the same
  Apple silicon SoC.
- **Host OS and hypervisor TCB**: Security depends on macOS kernel, App Sandbox, and Apple
  `Hypervisor.framework` correctness.
- **Scope of caller-supplied `SandboxGrants`**: App Sandbox temporary exceptions follow absolute
  paths. Granting broad directories (such as `$HOME` or `/`) weakens confinement; callers should
  grant only the specific image, layer, or workspace directories needed and avoid untrusted
  symlinks inside granted trees. Note also that macOS App Sandbox permits a binary to read files in
  its own executable directory; place the signed runner binary in its own directory separate from
  ungranted host secrets.
- **Explicit unsandboxed opt-out**: Passing `--allow-unsandboxed` or running `HvfPlatform`
  in-process disables Boundary 1; use `HelperPlatform` with default App Sandbox confinement for
  untrusted workloads.
- **Trusted-host secret reflection and boundary ports**: `poet-vm` does not broker secrets on its
  own. Any bytes placed into guest memory, stdin, environment variables, snapshot images, or an
  attached boundary port are observable by the untrusted guest. Callers that inject credentials at
  a host proxy (such as `poet-sandbox`'s secret broker) remain responsible for preventing secret
  reflection back into guest-visible HTTP responses, logs, or error bodies.
- **Resource exhaustion**: Guest memory is bounded by the configured pool and layer write budget,
  and callers can enforce wall-clock deadlines via `poet_vm::Cancel`. Without caller-supplied
  cancellation, a guest can still consume host CPU time.
- **Platform support**: Behavioral verification covers macOS on Apple silicon (`aarch64-apple-darwin`)
  only. Linux and Windows are not verified.

## 6. Verification matrix

| Security property | ADR claim | Verification command |
|---|---|---|
| Syscall decoding & ELF loading fuzzing (zero panics) | `security-hardening/c1` | `cargo test -p poet-vm-linux --test fuzz_surfaces` |
| Image & layer parsing fuzzing (zero panics) | `security-hardening/c2` | `cargo test -p poet-vm-image --test fuzz_image` |
| Ring memory fuzzing (zero panics) | `security-hardening/c2` | `cargo test -p poet-vm-ring --test fuzz_ring` |
| Hardware page protections, W^X, guard pages, NX signal trampoline | `security-hardening/c3` | `cargo test -p poet-vm-hvf --test protections && cargo test -p poet-vm-hvf --test signals` |
| Default macOS App Sandbox enforcement & confinement | `security-hardening/c4` | `cargo test -p poet-vm-runner --test sandbox && cargo test -p poet-vm-runner --test helper` |
| Continuous libFuzzer targets (nightly) | `security-hardening/c1`, `security-hardening/c2` | `cargo +nightly fuzz run <target>` in `fuzz/` |
