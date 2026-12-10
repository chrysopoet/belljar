# belljar-linux

The sentry's answers to the file calls: `openat`, `close`, `read`, `lseek`, `getdents64`, `fstat`, `newfstatat`. `no_std`, so it runs in the guest. Every other call is forwarded to the host, which refuses it.

- Paths are read in place from the program's memory through the `Memory` trait.
- A folder's listing is `.`, `..`, then the children in the image's order, one record per call.
- A buffer too small for the next record is `EINVAL`, never 0 (0 is the end of the folder).
- Read-only: writable flags give `EROFS`; a symlink that leaves the image gives `ENOENT`.

Tests: `tests/answers.rs` (the answers), `tests/properties.rs` (random calls never panic, listings are complete at each buffer size), `tests/cost.rs` (ignored; the per-call cost on the host).
