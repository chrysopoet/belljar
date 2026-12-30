# belljar-runner

Reusable out-of-process helper runner with default macOS App Sandbox confinement and
`com.apple.security.hypervisor` entitlement isolation for `belljar`, decided in
[ADR hfk2](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md)
and hardened in
[ADR trbk](../../docs/adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md).

## Why

On macOS Apple silicon, `Hypervisor.framework` requires the executing binary to hold the
`com.apple.security.hypervisor` entitlement. Downstream projects embedding `belljar` can confine
that entitlement to the small `belljar-runner` helper binary instead of signing their main
executable. By default, `belljar-runner` also enforces `com.apple.security.app-sandbox` and only
accesses filesystem paths explicitly granted via `SandboxGrants`. See the
[Threat Model](../../docs/threat-model.md).

## What it provides

| Item | Does |
|---|---|
| `entitlement::SANDBOXED_HYPERVISOR_ENTITLEMENTS` | Default Apple entitlements plist enabling `com.apple.security.app-sandbox` and `com.apple.security.hypervisor` with no extra path or network grants |
| `entitlement::SandboxGrants` / `entitlements_plist(&grants)` | Builds narrow read-only and read-write App Sandbox temporary path exceptions (canonicalized and XML-escaped) |
| `entitlement::HYPERVISOR_ENTITLEMENTS` | Hypervisor-only plist XML for explicit unsandboxed opt-out (`--allow-unsandboxed`) |
| `entitlement::has_hypervisor_entitlement()` / `has_app_sandbox_entitlement()` | Queries macOS `Security.framework` for the running image's entitlements (zero third-party crates) |
| `entitlement::codesign_hypervisor(path)` / `codesign_sandboxed(path, &grants)` | Ad-hoc signs and verifies a helper binary with App Sandbox + Hypervisor on macOS |
| `entitlement::stage_signed_copy(src, dst)` / `stage_signed_copy_with_grants(src, dst, &grants)` | Copies a helper binary to a fresh destination and signs the copy (never re-signs in place) |
| `HelperPlatform` | Implements `belljar::Platform` over a dedicated `belljar-runner` helper process |
| `belljar-runner` | Helper binary speaking protocol 1 over framed stdio, embedding `__TEXT,__info_plist` on macOS and requiring both `hypervisor` and `app-sandbox` entitlements by default (pass `--allow-unsandboxed` to opt out) |
| `serve` / `serve_stdio` | Server-side request loop usable with any `belljar::Platform` (including `FakePlatform` in tests) |

## Embedding from an unsigned host binary on macOS

Use `HelperPlatform` when your main binary should not carry `com.apple.security.hypervisor`:

```rust,no_run
use std::path::Path;
use belljar::{Platform, World};
use belljar_layer::{snapshot, DirSource};
use belljar_runner::{entitlement, HelperPlatform};

# fn run_example(tree: &Path, image: &Path, runner_bin: &Path, signed_runner: &Path, elf: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
snapshot(&DirSource::new(tree), image)?;
entitlement::stage_signed_copy(runner_bin, signed_runner)?;
let mut platform = HelperPlatform::new(signed_runner)?;
let outcome = platform.run(&World::new(elf).image(image))?;
assert_eq!(outcome.status, 0);
# Ok(())
# }
```
