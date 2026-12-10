# belljar-linux

The sentry's answers to the file calls: `openat`, `close`, `read`, `lseek`, `getdents64`, `fstat`, `newfstatat`, and to the memory calls: `brk`, `mmap`, `munmap`, `mprotect`, `madvise` (in `heap.rs`). `no_std`, so it runs in the guest. Every other call is forwarded to the host, which refuses it.

- The memory calls allocate from an arena of whole 2 MiB blocks inside the program's part of the region. A mapping is placed from the top down; a file mapping is refused with `ENODEV`, and `mremap`, `MAP_FIXED` and `MAP_SHARED` are refused ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), [ADR 0011](../../docs/adr/0011-runtime-guest-memory-as-built.md)).
- Every page handed out is zeroed first through `Memory::zero`, whether new, freed or given back and mapped again.
- A block that stays free past the hold time, above the warm reserve, is given back to the host through `Heap::release_due`; the adapter does the give-back ([ADR 0010](../../docs/adr/0010-runtime-guest-memory.md), decision 4).

- Paths are read in place from the program's memory through the `Memory` trait.
- A folder's listing is `.`, `..`, then the children in the image's order, one record per call.
- A buffer too small for the next record is `EINVAL`, never 0 (0 is the end of the folder).
- Read-only: writable flags give `EROFS`; a symlink that leaves the image gives `ENOENT`.

Tests: `tests/answers.rs` (the answers), `tests/properties.rs` (random calls never panic, listings are complete at each buffer size, random memory calls never panic), `tests/cost.rs` (ignored; the per-call cost on the host). The memory calls' answers run on the hypervisor in `belljar-hvf/tests/heap.rs`.
