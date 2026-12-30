+++
id = "chrysopoet/belljar/hfk2"
area = "design"
needs = ["chrysopoet/belljar/4bc4"]

[[claim]]
id = "c1"
text = "Every crate in belljar obeys the consolidated ADR kftc dependency rules with zero sibling relative paths or ampoule dependencies."
check = "test crates/belljar-consumer/tests/architecture.rs::every_crate_depends_only_on_its_allowed_crates"

[[claim]]
id = "c2"
text = "Consolidated image and layer crates (belljar-image, belljar-layer, belljar-erofs, belljar-fsevents) pass the end-to-end golden path consumer test inside belljar."
check = "test crates/belljar-consumer/tests/image_golden_path.rs::the_golden_path_runs"

[[claim]]
id = "c3"
text = "belljar-runner provides a reusable out-of-process HelperPlatform implementing belljar::Platform over the versioned runner protocol and macOS hypervisor entitlement helpers."
check = "test crates/belljar-consumer/tests/runner.rs::helper_platform_runs_and_snapshots_over_the_runner_protocol"
+++
# Consolidate image and layer crates into belljar and provide a reusable macOS helper runner

## Context

`belljar` previously depended on sibling `../../carboy/src` path dependencies (`carboy`, `carboy-fs`, `carboy-testkit`), preventing standalone Git-tag builds and splitting one tightly coupled process-VM stack across two repositories. In addition, embedding `belljar` on macOS required downstream callers to duplicate the `com.apple.security.hypervisor` entitlement plist, `Security.framework` entitlement inspection, and an out-of-process signed helper-runner pattern from `ampoule-belljar` so their main binaries do not need the hypervisor entitlement. Finally, `belljar-hvf`'s `build.rs` failed with generic errors when `aarch64-unknown-none-softfloat` or `ld.lld` was missing or installed in Homebrew's keg-only prefix.

Under project ADRs `chrysopoet/3rsm`, `chrysopoet/t82y`, and `chrysopoet/kftc`, `belljar` is a standalone Wave 1 building block dual-licensed under `MIT OR Apache-2.0`.

## Current State

1. **Consolidate `carboy` crates inside `belljar` under ADR `kftc` naming:**
   - `belljar-image` (formerly `carboy`): `no_std` snapshot image format, reader, path resolution, read set, diff, extents, and layers; `std` feature for building images. Depends only on optional `sha2` under `std`.
   - `belljar-layer` (formerly `carboy-fs` + `carboy-walk`): host folder walker (`walk::DirSource` with `getattrlistbulk` on macOS), atomic `snapshot`, `MappedImage`, `Line`, `LayerFile`, `LayerTree`, `ExtentFile`, and checkpoint archives. Depends on `belljar-image`, `memmap2`, and `libc` (Unix).
   - `belljar-erofs` (formerly `carboy-erofs`): EROFS sidecar metadata writer referencing `belljar-image` data blocks. Depends only on `belljar-image`.
   - `belljar-fsevents` (formerly `carboy-fsevents`): macOS FSEvents change journal adapter. Depends only on `belljar-image`.
   - Fold `carboy-testkit` into `belljar-testkit` (`belljar_testkit::image`) so all test doubles live in one testkit crate.
   - Fold `carboy-consumer` tests into `belljar-consumer` and enforce zero `ampoule` or external `carboy` dependencies in `architecture.rs`.

2. **Provide a reusable macOS helper-runner crate (`belljar-runner`):**
   - Expose `belljar_runner::entitlement`: `HYPERVISOR_ENTITLEMENTS` XML plist, `has_hypervisor_entitlement()` via macOS `Security.framework` / `CoreFoundation.framework` with zero third-party crate dependencies, `codesign_hypervisor()`, and `stage_signed_copy()` (copying to a fresh path and ad-hoc signing without mutating the source binary in place).
   - Expose stable runner exit codes (`EXIT_USAGE`, `EXIT_FAILED`, `EXIT_PROTOCOL`, `EXIT_NO_PLATFORM`, `EXIT_ENTITLEMENT`) and versioned framed stdio protocol (`PROTOCOL`, `serve_stdio`).
   - Ship the `belljar-runner` helper binary and `HelperPlatform` (implementing `belljar::Platform`) so any unsigned downstream binary can spawn a signed helper process to run and snapshot Linux worlds.

3. **Improve `belljar-hvf` sentry build diagnostics and reproducibility:**
   - Watch `../belljar-image` instead of sibling `../../../../carboy`.
   - Invoke `belljar-sentry` with `--locked --offline` so builds from read-only Cargo Git checkouts never mutate `Cargo.lock` or touch the network.
   - Preflight `rustup`, the installed `aarch64-unknown-none-softfloat` target, and `ld.lld` (searching `BELLJAR_LLD`, `PATH`, `/opt/homebrew/opt/lld/bin/ld.lld`, and `/usr/local/opt/lld/bin/ld.lld`) with actionable remediation commands on failure.
   - Support an optional pinned prebuilt sentry override via `BELLJAR_SENTRY_BIN` (with optional `BELLJAR_SENTRY_SHA256` verification) validated for the required `isb` entry instruction at `0x800`.

4. **Licensing and v0.1.0 release readiness:**
   - Ship `LICENSE-MIT` and `LICENSE-APACHE`, set workspace `version = "0.1.0"`, `rust-version = "1.89"`, `license = "MIT OR Apache-2.0"`, and `repository = "https://github.com/chrysopoet/belljar"`.

### Rejected alternatives

- **Keep `carboy` as a separate Git-tag dependency:** doubles release coordination for an image format whose primary reader is `belljar-sentry` and complicates single-repo adoption.
- **Keep a separate `belljar-walk` crate:** `DirSource` is ~500 lines with zero extra dependencies and is almost always paired with `belljar-layer::snapshot`; folding it into `belljar_layer::walk` matches the four-crate layout in ADR `3rsm` and ADR `t82y`.
- **Add `core-foundation` or `serde` to `belljar-runner`:** calling `Security.framework` / `CoreFoundation.framework` directly and using a minimal framed binary protocol keeps `belljar-runner` at zero third-party dependencies.

## Consequences

- `belljar` builds and passes all tests from a single clone or pinned Git tag with no sibling repositories.
- Downstream embedders (including `ampoule` in the next consolidation step) can depend on `belljar` via a single Git tag and reuse `belljar-runner`'s entitlement helpers and/or `HelperPlatform` without signing their main binary.
- `repos/carboy` is superseded as a dependency of `belljar` (downstream `ampoule` migration happens in `chrysopoet/ampoule-consolidate-packs`).
