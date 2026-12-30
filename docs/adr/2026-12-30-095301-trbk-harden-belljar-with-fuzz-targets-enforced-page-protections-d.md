+++
id = "chrysopoet/belljar/trbk"
area = "design"
needs = ["chrysopoet/belljar/2qux", "chrysopoet/belljar/tu5k", "chrysopoet/belljar/hfk2"]

[[claim]]
id = "c1"
text = "Deterministic fuzz harnesses cover belljar-linux syscall decoding and ELF loading over untrusted inputs with zero crashes."
check = "test crates/belljar-linux/tests/fuzz_surfaces.rs::syscall_decoding_and_elf_loading_never_panic_on_untrusted_input"

[[claim]]
id = "c2"
text = "Deterministic fuzz harnesses cover belljar-image parsing and belljar-ring shared memory over untrusted inputs with zero crashes."
check = "test crates/belljar-image/tests/fuzz_image.rs::untrusted_image_and_layer_inputs_never_panic"

[[claim]]
id = "c3"
text = "Guest memory page protections (PROT_READ, PROT_WRITE, PROT_EXEC, PROT_NONE, ELF segment flags, mprotect) and stack/thread guard pages are hardware-enforced on Apple silicon."
check = "test crates/belljar-hvf/tests/protections.rs::memory_page_protections_and_guard_pages_are_enforced"

[[claim]]
id = "c4"
text = "belljar-runner enforces macOS App Sandbox confinement alongside com.apple.security.hypervisor by default, blocking ungranted host files and rejecting unsandboxed runners."
check = "test crates/belljar-runner/tests/sandbox.rs::default_runner_enforces_macos_app_sandbox_confinement"
+++
# Harden belljar with fuzz targets, enforced page protections, default App Sandbox runner, and a threat model

## Context

Belljar isolates untrusted aarch64 Linux programs inside a hardware-virtualized machine managed by a `no_std` Rust sentry (`belljar-sentry` + `belljar-linux`) hosted on macOS Apple silicon via `Hypervisor.framework` (`belljar-hvf` + `belljar-runner`).

Before this hardening pass, four defense-in-depth gaps remained:

1. **Untrusted input fuzz coverage (`belljar/fuzz-and-fault-tests`)**: Syscall decoding, ELF loading, carboy image/layer parsing, and shared ring memory decode untrusted guest or image inputs. While unit tests and one ring property test existed, continuous fuzz targets covering all four surfaces plus deterministic seeded fuzz suites in `cargo test` were missing.
2. **Enforced memory page protections and guard pages (`belljar/enforced-protections`)**: `belljar-linux::Heap` accepted every `mmap` and `mprotect` protection bit without tracking or enforcing them, and `belljar-sentry` mapped anonymous guest blocks as RWX (`AP_EL0 | PXN`, no `UXN` or `AP_RO`). Writes to read-only mappings, execution of non-executable stack/heap pages (W^X violation), and accesses to `PROT_NONE` thread stack guard pages did not fault.
3. **Default macOS App Sandbox confinement on `belljar-runner` (`belljar/host-sandbox`)**: `belljar-runner` was signed with `com.apple.security.hypervisor` alone. macOS App Sandbox confinement existed only in an experimental CLI reader packaging script (`crates/belljar-cli/tools/sandbox-reader.zsh`), not as the default runner posture (`Hypervisor -> Rust Sentry -> App Sandbox`).
4. **Published Threat Model**: Belljar lacked a single concrete Threat Model document explaining its three-layer isolation boundary, untrusted input surfaces, enforced hardware protections, and explicit limitations (including trusted-host secret reflection limits when paired with a host proxy).

## Current State

1. **Continuous fuzz targets and deterministic seeded property suites**:
   - Add standard libFuzzer/`cargo-fuzz` targets under `fuzz/fuzz_targets/` covering all four untrusted surfaces:
     - `fuzz_syscall_decoding` (`belljar-linux` `Sentry::syscall` over arbitrary syscall numbers, registers, paths, flags, and bounded guest memory/layer state),
     - `fuzz_elf_loading` (`belljar-linux::elf` `read`, `interpreter`, `range_for`, `place`, `write_stack`, and `exec::script`),
     - `fuzz_image_parsing` (`belljar-image` `Image::open`, `Image::open_tables`, `LayerView::open`, extents, and journal readers),
     - `fuzz_ring_memory` (`belljar-ring` `request`, `claim`, and `write_call`).
   - Mirror each surface with deterministic seeded fuzz/property integration tests runnable on stable Rust under `cargo test` so every CI and local verification pass exercises thousands of structured, mutated, and raw inputs with zero crashes.

2. **Hardware-enforced guest memory protections and guard pages**:
   - Parse ELF `p_flags` (`PF_R`, `PF_W`, `PF_X`) in `belljar-linux::elf::Segment` and propagate segment permissions on both initial load (`belljar-hvf`) and `execve` (`belljar-linux`).
   - Track per-span Linux protections (`PROT_NONE`, `PROT_READ`, `PROT_WRITE`, `PROT_EXEC`) in `belljar-linux::Heap` (merging adjacent spans only when protections match, and splitting cleanly on `mprotect`, `munmap`, and `mmap(MAP_FIXED)`).
   - Enforce ARM64 Stage-1 hardware attributes in `belljar-sentry` using `UXN` (non-executable whenever `PROT_EXEC` is absent), `AP_RO` plus a dedicated software bit `PROT_RO` (bit 57, distinct from `COW` bit 55 and `FILE` bit 56 so writes to genuinely read-only pages fault instead of triggering copy-on-write), and `GUARD` (invalid PTE, never lazily backed) for `PROT_NONE` pages.
   - Keep untouched or uniform 2 MiB anonymous blocks as L2 blocks; split to L3 4 KiB page tables only when a 2 MiB slot has non-uniform page protections or `PROT_NONE` guard pages.
   - Enforce non-executable heap (`brk`) and stack (`STACK_START..STACK_END`), keep the unmapped guard gap below the main stack, and honor `PROT_NONE` guard pages allocated by programs and thread runtimes (`mmap(..., PROT_NONE)` + `mprotect`).
   - Check `PROT_NONE` / `PROT_RO` in `GuestMemory::bytes` and `GuestMemory::bytes_mut` so syscalls passing protected buffers return `-EFAULT` cleanly instead of causing an EL1 abort.

3. **Default macOS App Sandbox confinement on `belljar-runner`**:
   - Embed a minimal `__TEXT,__info_plist` (`org.chrysopoet.belljar.runner`) into `belljar-runner` via `build.rs` on macOS so standalone Mach-O binaries activate macOS App Sandbox cleanly without requiring a `.app` bundle wrapper.
   - Sign `belljar-runner` with both `com.apple.security.app-sandbox = true` and `com.apple.security.hypervisor = true` by default in `stage_signed_copy` / `codesign_hypervisor`, plus explicit least-privilege path grants via `SandboxGrants` (`read_only` and `read_write` temporary exceptions, no network entitlements, no root wildcard).
   - Require both `com.apple.security.hypervisor` and `com.apple.security.app-sandbox` at `belljar-runner` startup on `aarch64-apple-darwin` (exiting with `EXIT_ENTITLEMENT` otherwise, unless `--allow-unsandboxed` is explicitly passed for debugging).

4. **Concrete Threat Model**:
   - Publish `docs/threat-model.md` linked from `README.md`, documenting the three-layer defense (`Hypervisor.framework` -> `no_std` Rust Sentry -> macOS App Sandbox), untrusted input boundaries, enforced memory protections, verification commands, and explicit security boundaries (including trusted-host secret reflection limits, single-host Apple silicon verification scope, and side-channel boundaries).

## Consequences

- Untrusted guest code cannot write to `PROT_READ` mappings or `.rodata`, cannot execute code from NX heap/stack/data pages (W^X), and faults cleanly on main stack overflow or `PROT_NONE` thread guard pages.
- A compromised `belljar-runner` process is confined by macOS App Sandbox with no network access and no access to host files outside explicit `SandboxGrants`.
- Existing test programs that previously executed code directly from `.bss` without `mprotect` (such as `events.c` JIT cache test) must mark their code page executable via `mprotect`, matching real Linux behavior.
- Callers staging `belljar-runner` for worlds that read images or write layers/snapshots outside the runner's own directory pass explicit `SandboxGrants` via `stage_signed_copy_with_grants`.
