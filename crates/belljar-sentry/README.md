# belljar-sentry

The guest program: runs `belljar-linux` at EL1 for the `aarch64-unknown-none-softfloat` target. Outside the workspace, with its own `[workspace]`, because it is built for the guest and not the host. `belljar-hvf`'s build script builds it with the rustup toolchain.

- Built for the soft-float target, so its code uses the general registers only and a system call keeps the program's SIMD registers ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- Built with `-C target-feature=+lse,-strict-align`: the read set's atomics are about 5× slower as load-exclusive loops in the guest ([ADR 0008](../../docs/adr/0008-step-4a-measured-gates-and-the-open-gaps.md)), and carboy's tables are read with unaligned loads ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- It writes no system register while it answers a call. One that does must follow the write with `isb`: a call's entry and return do not synchronize context ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md), decision 2).
- `sentry.ld` puts the vector table at 0x0 and the start code at 0x800; `build.rs` in `belljar-hvf` asserts the start code's address.
- Writes to fds 1 and 2, and `exit_group`, are forwarded to the host with `hvc #0`.
