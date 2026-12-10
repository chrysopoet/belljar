# belljar-hvf

The macOS (aarch64) platform: a process VM on Hypervisor.framework. Implements `belljar::Platform`. On other systems `HvfPlatform` is a stub that returns `Error::NoPlatform`.

- One VM per process (a framework rule). Test and run binaries need the `com.apple.security.hypervisor` entitlement; `.cargo/sign-and-run.sh` signs them.
- `build.rs` builds the sentry for `aarch64-unknown-none-softfloat` with rustup's toolchain, and removes the outer build's `RUSTFLAGS` from its environment. It rebuilds it when the sentry, `belljar-linux` or carboy's core changes.
- `layout::sctlr` gives the guest's `SCTLR_EL1`: where the vCPU reports FEAT_ExS, a system call's entry and return do not synchronize context ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- A run's elapsed ticks are the guest's counter at the program's end minus at its start, both read by the sentry.
- `layout.rs` holds the guest memory layout; `elf.rs` parses a static program (refuses `PT_INTERP` and `PT_DYNAMIC`).
- The image is mapped read-only from its file at 0x8000_0000, after `carboy_fs::MappedImage::open` checks its structure.

Tests: `tests/hypervisor.rs` (the contract, a tree read whole and its ticks, damage refused), `tests/footprint.rs` (the 64 MiB image adds under 1 MiB). `examples/footprint.rs` prints the footprint as one ledgerbook run.
