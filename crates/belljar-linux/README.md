# belljar-linux

The sentry's answers to the file calls: `openat`, `close`, `read`, `lseek`, `getdents64`, `fstat`, `newfstatat`, and to the memory calls: `brk`, `mmap`, `munmap`, `mprotect`, `madvise` (in `heap.rs`). `no_std`, so it runs in the guest. Every other call is forwarded to the host, which refuses it.

- The memory calls allocate from an arena of whole 2 MiB blocks inside the program's part of the region. A mapping is placed from the top down; a file mapping is refused with `ENODEV`, and `mremap`, `MAP_FIXED` and `MAP_SHARED` are refused ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), [ADR 0011](../../docs/adr/0011-runtime-guest-memory-as-built.md)).
- Every page handed out is zeroed first through `Memory::zero`, whether new, freed or given back and mapped again.
- A block that stays free past the hold time, above the warm reserve, is given back to the host through `Heap::release_due`; the adapter does the give-back ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), decision 4).

- Paths are read in place from the program's memory through the `Memory` trait.
- A folder's listing is `.`, `..`, then the children in the image's order, one record per call.
- A buffer too small for the next record is `EINVAL`, never 0 (0 is the end of the folder).
- A sealed world (no layer) is read-only: writable flags and the writing calls give `EROFS`.
- A world with a layer (`layer.rs`, `Sentry::with_layer`) answers the writing calls through carboy's `Layer` in the layer zone: `mkdirat`, `unlinkat`, `renameat`, `renameat2`, `symlinkat`, `readlinkat`, `ftruncate`, `fchmod`, `fchmodat`, `utimensat`, `pwrite64`, `pread64`, `fsync`, `fdatasync`, and `openat` with `O_CREAT`, `O_EXCL`, `O_TRUNC`, `O_APPEND`. carboy's outcomes become errnos in `layer_errno`. A write takes at most `MAX_WRITE` (1 MiB) and returns a short count past it; a write past the budget returns `Step::Spill` and changes nothing until the host has spilled. While the layer holds no change, reads take the sealed paths ([ADR 0023](../../docs/adr/0023-step-4c-a-world-writes-a-layer-and-spills.md)).
- A path is a 4 KiB buffer on the sentry's stack, filled where its caller keeps it and never moved; a read through a layer looks its file up once ([ADR 0024](../../docs/adr/0024-paths-are-filled-in-place.md)).
- Paths resolve over the image or the merged view with the same rules: an absolute symlink target from the world's root, `..` at the root stays there, 40 links at most ([ADR 0023](../../docs/adr/0023-step-4c-a-world-writes-a-layer-and-spills.md), decision 9).

Tests: `tests/answers.rs` (the answers), `tests/layer.rs` (the writing calls, their errnos, the spill request, the short write, random calls on a layer never panic), `tests/properties.rs` (random calls never panic, listings are complete at each buffer size, random memory calls never panic), `tests/cost.rs` (ignored; the per-call cost on the host, sealed and with a layer). The memory calls' answers run on the hypervisor in `belljar-hvf/tests/heap.rs`.
