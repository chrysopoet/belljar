# belljar-sentry

The guest program: runs `belljar-linux` at EL1 for the `aarch64-unknown-none-softfloat` target. Outside the workspace, with its own `[workspace]`, because it is built for the guest and not the host. `belljar-hvf`'s build script builds it with the rustup toolchain.

- Built for the soft-float target, so its code uses the general registers only and a system call keeps the program's SIMD registers ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- Built with `-C target-feature=+lse,-strict-align`: the read set's atomics are about 5× slower as load-exclusive loops in the guest ([ADR 0008](../../docs/adr/0008-step-4a-measured-gates-and-the-open-gaps.md)), and carboy's tables are read with unaligned loads ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md)).
- It writes no system register while it answers a call. One that does must follow the write with `isb`: a call's entry and return do not synchronize context ([ADR 0009](../../docs/adr/0009-step-4a-the-walk-meets-its-gate.md), decision 2).
- `sentry.ld` puts the vector table at 0x0 and the start code at 0x800; `build.rs` in `belljar-hvf` asserts the start code's address.
- Writes to fds 1 and 2, and `exit_group`, are forwarded to the host with `hvc #0`.
- Zeroes memory with `dc zva` over the cache block size from `DCZID_EL0`, and bytes for an unaligned edge ([ADR 0011](../../docs/adr/0011-runtime-guest-memory-as-built.md), decision 3). A byte loop is about ten times slower than `dc zva`.
- Reads the arena's bounds and the warm reserve from the control block at `CONTROL + 24`, `+32` and `+40`: `heap_base`, `heap_limit` and the reserve ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md)).
- Says where the image is (`Memory::image_address`, `image_span`): the image is mapped where the sentry reads it, so a mapping of an image file is the bytes' own address ([ADR 0026](../../docs/adr/0026-step-5a-mmap-of-an-image-file.md)).
- Gives a block back to the host with `hvc #3`, with its address and length in x0 and x1, after a call that frees one ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), decision 4).
- Reads the layer zone's words from the control block at `CONTROL + 64` and gives them to `Sentry::with_layer`. A `Step::Spill` is sent to the host with `hvc #4` (first page in x0, count in x1), and the call is retried; a non-zero answer faults ([ADR 0023](../../docs/adr/0023-step-4c-a-world-writes-a-layer-and-spills.md)).
- Writes to fds 1 and 2 go to the ring in the sentry's block when the host turns it on, and fall back to `hvc #0` otherwise ([ADR 0021](../../docs/adr/0021-the-ring-in-the-sentrys-block.md)). The layout and the claim rule are in [`belljar-ring`](../belljar-ring/README.md).
