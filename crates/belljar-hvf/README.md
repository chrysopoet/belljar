# belljar-hvf

The macOS (aarch64) platform: a process VM on Hypervisor.framework. Implements `belljar::Platform`. On other systems `HvfPlatform` is a stub that returns `Error::NoPlatform`.

- One VM per process (a framework rule). Test and run binaries need the `com.apple.security.hypervisor` entitlement; `.cargo/sign-and-run.sh` signs them.
- `build.rs` builds the sentry for `aarch64-unknown-none-softfloat` with rustup's toolchain, and removes the outer build's `RUSTFLAGS` from its environment. It rebuilds it when the sentry, `belljar-linux` or carboy's core changes.
- `layout::sctlr` gives the guest's `SCTLR_EL1`: where the vCPU reports FEAT_ExS, a system call's entry and return do not synchronize context ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- A run's elapsed ticks are the guest's counter at the program's end minus at its start, both read by the sentry.
- `layout.rs` holds the guest memory layout; `elf.rs` parses a static program (refuses `PT_INTERP` and `PT_DYNAMIC`).
- Each world maps a fresh, zeroed region of 64 MiB and unmaps it when the world ends, so no world reads what another wrote (ADR 0014). A reset that keeps the region is rejected by measurement: zeroing the program's whole range costs about 4 ms a MiB (ADR 0015).
- The image is mapped read-only from its file at 0x8000_0000. Its structure is checked by `carboy_fs::MappedImage::open` once per image: a platform remembers the identity of each image it has checked, and maps an unchanged one without checking it again (ADR 0012).
- The control block at the sentry's `CONTROL` holds the arena's bounds and the warm reserve: `heap_base` at +24 (the program's loaded end, rounded up to 2 MiB), `heap_limit` at +32 (the stack's reserve, rounded down to 2 MiB) and `reserve` at +40 (64 MiB by default; `with_warm_reserve` changes it for measurements) ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), [ADR 0011](../../docs/adr/0011-runtime-guest-memory-as-built.md)).
- Answers `hvc #3`, the give-back: it unmaps the 2 MiB block the sentry names from the VM, marks its host pages reusable, and maps the block again over the same pages, so the host can take the memory back and the next touch is a fresh page. A block that is not a whole 2 MiB block of the program's memory is refused as a guest fault ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), decision 4).

Tests: `tests/hypervisor.rs` (the contract, a tree read whole and its ticks, damage refused), `tests/footprint.rs` (the 64 MiB image adds under 1 MiB), `tests/heap.rs` (the memory calls and the give-back, on the hypervisor). `examples/footprint.rs` prints the footprint as one ledgerbook run. `examples/start.rs` and `examples/start_parts.rs` time a world's start and the image check (ADR 0012). `examples/zero_cost.rs` times zeroing warm memory, the floor of any exact reset (ADR 0015).
