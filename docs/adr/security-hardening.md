+++
id = "chrysopoet/vm/security-hardening"
area = "design"
needs = ["chrysopoet/vm/process-vm-architecture", "chrysopoet/vm/memory-layers-and-resets"]

[[claim]]
id = "c1"
text = "Deterministic fuzz harnesses cover poet-vm-linux syscall decoding and ELF loading over untrusted inputs with zero crashes"
check = "test crates/poet-vm-linux/tests/fuzz_surfaces.rs::syscall_decoding_and_elf_loading_never_panic_on_untrusted_input"

[[claim]]
id = "c2"
text = "Deterministic fuzz harnesses cover poet-vm-image parsing and poet-vm-ring shared memory over untrusted inputs with zero crashes"
check = "test crates/poet-vm-image/tests/fuzz_image.rs::untrusted_image_and_layer_inputs_never_panic"

[[claim]]
id = "c3"
text = "Guest memory page protections (PROT_READ, PROT_WRITE, PROT_EXEC, PROT_NONE, ELF segment flags, mprotect) and stack/thread guard pages are hardware-enforced on Apple silicon"
check = "test crates/poet-vm-hvf/tests/protections.rs::memory_page_protections_and_guard_pages_are_enforced"

[[claim]]
id = "c4"
text = "poet-vm-runner enforces macOS App Sandbox confinement alongside com.apple.security.hypervisor by default, blocking ungranted host files and rejecting unsandboxed runners"
check = "test crates/poet-vm-runner/tests/sandbox.rs::default_runner_enforces_macos_app_sandbox_confinement"
+++

# Security Hardening: Fuzzing, Hardware Page Protections, App Sandbox Runner, and Threat Model

## Current State

- **Continuous fuzz targets and deterministic regression suites:**
  - `cargo-fuzz` / libFuzzer targets under `fuzz/fuzz_targets/` cover all four untrusted input boundaries: `fuzz_syscall_decoding` (`poet-vm-linux::Sentry`), `fuzz_elf_loading` (`poet-vm-linux::elf`), `fuzz_image_parsing` (`poet-vm-image` / `poet-vm-layer`), and `fuzz_ring_memory` (`poet-vm-ring`).
  - Matching deterministic seeded property suites run under `cargo test` on stable Rust (`poet-vm-linux/tests/fuzz_surfaces.rs`, `poet-vm-image/tests/fuzz_image.rs`, `poet-vm-ring/tests/fuzz_ring.rs`).
- **Hardware-enforced guest memory protections and guard pages:**
  - Anonymous mappings, heap (`brk`), and stacks default to non-executable (`UXN`); executing from them triggers a hardware instruction abort (`GuestFault`).
  - ELF `PT_LOAD` permissions (`PF_R`, `PF_W`, `PF_X`) and `mprotect` transitions are enforced in ARMv8-A stage-1 descriptors, with W^X cache synchronization (`PROT_READ|PROT_WRITE` -> `PROT_READ|PROT_EXEC` revoking write access) and `PROT_NONE` guard pages preserving backing data while faulting EL0 accesses and returning `-EFAULT` on EL1 syscall buffer checks.
  - Addresses below `0x10000` remain unmapped guard pages; `rt_sigreturn` runs from a dedicated read-only EL0-executable trampoline page (`SIGRETURN_VA`) so signal stacks stay non-executable.
- **Default macOS App Sandbox confinement on `poet-vm-runner`:**
  - `poet-vm-runner` embeds a `__TEXT,__info_plist` section at build time and default signing helpers apply both `com.apple.security.app-sandbox` and `com.apple.security.hypervisor` with no broad filesystem or network exceptions.
  - Explicit path access uses narrow `SandboxGrants` temporary exceptions (`read-only` / `read-write`).
  - At startup on `aarch64-apple-darwin`, `poet-vm-runner` verifies both entitlements via `Security.framework` and exits with code `5` (`RunnerError::MissingEntitlement`) if either is absent unless `--allow-unsandboxed` is passed explicitly.
- **Published Threat Model:** [docs/threat-model.md](../threat-model.md) documents all four trust boundaries, protected assets, adversary assumptions, mitigations, and residual risks.

## Rationale & Trade-offs

- **Three-layer defense in depth:** Combining hardware VM isolation (stage-2 MMU), EL0/EL1 stage-1 page protections, and macOS App Sandbox confinement on `poet-vm-runner` bounds blast radius even if a bug were discovered in the EL1 sentry or host platform adapter.
- **Deterministic seeded fuzz suites alongside libFuzzer:** Nightly `cargo-fuzz` enables deep coverage-guided exploration, while stable seeded tests run in ordinary CI and `cargo test` without requiring nightly toolchains.
- **Explicit `--allow-unsandboxed` opt-out:** Failing closed when `com.apple.security.app-sandbox` is missing ensures callers never silently run an unconfined hypervisor helper by accident.

## Verification

- Deterministic fuzz regression suites: `cargo test -p poet-vm-linux --test fuzz_surfaces && cargo test -p poet-vm-image --test fuzz_image && cargo test -p poet-vm-ring --test fuzz_ring`
- Hardware page protections and signals: `cargo test -p poet-vm-hvf --test protections --test signals`
- App Sandbox runner confinement: `cargo test -p poet-vm-runner --test sandbox --test helper`
- Threat model: [docs/threat-model.md](../threat-model.md)
