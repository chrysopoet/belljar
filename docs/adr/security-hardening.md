+++
id = "chrysopoet/belljar/security-hardening"
area = "design"
needs = ["chrysopoet/belljar/process-vm-architecture", "chrysopoet/belljar/memory-layers-and-resets"]

[[claim]]
id = "c1"
text = "Deterministic fuzz harnesses cover belljar-linux syscall decoding and ELF loading over untrusted inputs with zero crashes"
check = "test crates/belljar-linux/tests/fuzz_surfaces.rs::syscall_decoding_and_elf_loading_never_panic_on_untrusted_input"

[[claim]]
id = "c2"
text = "Deterministic fuzz harnesses cover belljar-image parsing and belljar-ring shared memory over untrusted inputs with zero crashes"
check = "test crates/belljar-image/tests/fuzz_image.rs::untrusted_image_and_layer_inputs_never_panic"

[[claim]]
id = "c3"
text = "Guest memory page protections (PROT_READ, PROT_WRITE, PROT_EXEC, PROT_NONE, ELF segment flags, mprotect) and stack/thread guard pages are hardware-enforced on Apple silicon"
check = "test crates/belljar-hvf/tests/protections.rs::memory_page_protections_and_guard_pages_are_enforced"

[[claim]]
id = "c4"
text = "belljar-runner enforces macOS App Sandbox confinement alongside com.apple.security.hypervisor by default, blocking ungranted host files and rejecting unsandboxed runners"
check = "test crates/belljar-runner/tests/sandbox.rs::default_runner_enforces_macos_app_sandbox_confinement"
+++

# Security Hardening: Fuzzing, Hardware Page Protections, App Sandbox Runner, and Threat Model

## Current State

- **Continuous fuzz targets and deterministic regression suites:**
  - `cargo-fuzz` / libFuzzer targets under `fuzz/fuzz_targets/` cover all four untrusted input boundaries: `fuzz_syscall_decoding` (`belljar-linux::Sentry`), `fuzz_elf_loading` (`belljar-linux::elf`), `fuzz_image_parsing` (`belljar-image` / `belljar-layer`), and `fuzz_ring_memory` (`belljar-ring`).
  - Matching deterministic seeded property suites run under `cargo test` on stable Rust (`belljar-linux/tests/fuzz_surfaces.rs`, `belljar-image/tests/fuzz_image.rs`, `belljar-ring/tests/fuzz_ring.rs`).
- **Hardware-enforced guest memory protections and guard pages:**
  - Anonymous mappings, heap (`brk`), and stacks default to non-executable (`UXN`); executing from them triggers a hardware instruction abort (`GuestFault`).
  - ELF `PT_LOAD` permissions (`PF_R`, `PF_W`, `PF_X`) and `mprotect` transitions are enforced in ARMv8-A stage-1 descriptors, with W^X cache synchronization (`PROT_READ|PROT_WRITE` -> `PROT_READ|PROT_EXEC` revoking write access) and `PROT_NONE` guard pages preserving backing data while faulting EL0 accesses and returning `-EFAULT` on EL1 syscall buffer checks.
  - Addresses below `0x10000` remain unmapped guard pages; `rt_sigreturn` runs from a dedicated read-only EL0-executable trampoline page (`SIGRETURN_VA`) so signal stacks stay non-executable.
- **Default macOS App Sandbox confinement on `belljar-runner`:**
  - `belljar-runner` embeds a `__TEXT,__info_plist` section at build time and default signing helpers apply both `com.apple.security.app-sandbox` and `com.apple.security.hypervisor` with no broad filesystem or network exceptions.
  - Explicit path access uses narrow `SandboxGrants` temporary exceptions (`read-only` / `read-write`).
  - At startup on `aarch64-apple-darwin`, `belljar-runner` verifies both entitlements via `Security.framework` and exits with code `5` (`RunnerError::MissingEntitlement`) if either is absent unless `--allow-unsandboxed` is passed explicitly.
- **Published Threat Model:** [docs/threat-model.md](../threat-model.md) documents all four trust boundaries, protected assets, adversary assumptions, mitigations, and residual risks.

## Rationale & Trade-offs

- **Three-layer defense in depth:** Combining hardware VM isolation (stage-2 MMU), EL0/EL1 stage-1 page protections, and macOS App Sandbox confinement on `belljar-runner` bounds blast radius even if a bug were discovered in the EL1 sentry or host platform adapter.
- **Deterministic seeded fuzz suites alongside libFuzzer:** Nightly `cargo-fuzz` enables deep coverage-guided exploration, while stable seeded tests run in ordinary CI and `cargo test` without requiring nightly toolchains.
- **Explicit `--allow-unsandboxed` opt-out:** Failing closed when `com.apple.security.app-sandbox` is missing ensures callers never silently run an unconfined hypervisor helper by accident.

## Verification

- Deterministic fuzz regression suites: `cargo test -p belljar-linux --test fuzz_surfaces && cargo test -p belljar-image --test fuzz_image && cargo test -p belljar-ring --test fuzz_ring`
- Hardware page protections and signals: `cargo test -p belljar-hvf --test protections --test signals`
- App Sandbox runner confinement: `cargo test -p belljar-runner --test sandbox --test helper`
- Threat model: [docs/threat-model.md](../threat-model.md)
