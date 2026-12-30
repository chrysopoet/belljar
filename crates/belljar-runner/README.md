# belljar-runner

Reusable out-of-process helper runner and macOS `com.apple.security.hypervisor` confinement for
`belljar`, decided in [ADR hfk2](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md).

## Why

On macOS Apple silicon, `Hypervisor.framework` requires the executing binary to hold the
`com.apple.security.hypervisor` entitlement. Downstream projects embedding `belljar` can confine
that entitlement to the small `belljar-runner` helper binary instead of signing their main
executable.

## What it provides

| Item | Does |
|---|---|
| `entitlement::HYPERVISOR_ENTITLEMENTS` | The Apple entitlements plist XML granting `com.apple.security.hypervisor` |
| `entitlement::has_hypervisor_entitlement()` | Queries macOS `Security.framework` for the running image's hypervisor entitlement (zero third-party crates) |
| `entitlement::codesign_hypervisor(path)` | Ad-hoc signs and verifies a binary with the hypervisor entitlement on macOS |
| `entitlement::stage_signed_copy(src, dst)` | Copies a helper binary to a fresh destination and signs the copy (never re-signs in place) |
| `HelperPlatform` | Implements `belljar::Platform` over a dedicated `belljar-runner` helper process |
| `belljar-runner` | Helper binary speaking protocol 1 over framed stdio, checking entitlement before touching `Hypervisor.framework` |
| `serve` / `serve_stdio` | Server-side request loop usable with any `belljar::Platform` (including `FakePlatform` in tests) |
