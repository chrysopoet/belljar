+++
id = "46xa"
title = "The sentry copies memory 64 bytes a step"
date = 2026-12-12
needs = ["jf7t", "naan", "v64m", "7mfs", "me7t"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A read copies every byte at each alignment of file and buffer, and leaves the bytes beside the copy as they were"
check = "test crates/belljar-hvf/tests/copies.rs::a_read_copies_every_byte_at_every_alignment_and_nothing_beside"

[[claims]]
id = "c2"
text = "A fork's write to a shared 2 MiB block copies the whole block, and each side keeps every byte"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_write_copies_the_whole_block"
+++
# ADR 46xa: The sentry copies memory 64 bytes a step

## Context

The sentry is built for `aarch64-unknown-none-softfloat` ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)). Its own code is compiled without strict alignment, but the `memcpy` it links comes precompiled with the target's standard library, built for strict alignment. That `memcpy` copies 8 bytes a step: one load, one store, a compare and a branch.

A profile ([ADR v64m](../6-quality/v64m-a-worlds-program-counters-sampled-for-a-profile.md)) of carboy's cold build in a world, taken on 2026-12-12, put 487 of the sentry's 4,989 samples (9.8 %) in `memcpy`, most of them in that loop. A diagnostic build, thrown away after, recorded the link register in place of the program counter for samples in `memcpy`, which is a leaf, so it names the caller. Over three profiles, the callers were:

| Caller | Share of `memcpy` |
|---|---|
| `make_writable`: a fork's copy of a shared 2 MiB block on a write ([ADR naan](../3-interfaces/naan-fork-copy-on-write-blocks.md)) | about 57 % |
| `make_page_writable`: a 4 KiB page of a file copied on its first write ([ADR 7mfs](../4-data/7mfs-a-file-mapping-names-the-images-pages-in-4-kib-tables.md)) | about 15 % |
| carboy's `LayerView::read_at`: a read of a file | about 14 % |
| `read_exe`: a program read for `execve` | about 10 % |

Each of these runs under the sentry's lock, so every copy adds to the time the lock is held, and to the other vCPUs' wait for it. The same profiles put about half of the sentry's samples in the wait for the lock.

## Decision

1. **The sentry links a `memcpy` of its own** (`crates/belljar-sentry/src/memcpy.S`), which replaces the precompiled one: the linker takes the sentry's definition, and the map holds one `memcpy`.
2. **It copies 64 bytes a step** with four `ldp` and four `stp` of general registers, then 8 bytes a step, then single bytes. It uses no SIMD register, so a call still keeps the program's SIMD registers ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)).
3. **It does not align its accesses.** Every address the sentry reaches is Normal memory (`MAIR_EL1` is `0xff`, and every descriptor uses index 0), and `SCTLR_EL1.A` is clear, so an unaligned `ldp` or `stp` is allowed. `memmove` and `memset` stay the precompiled ones: the profile puts `memset` at 1 % and no sample in `memmove`.

### Criteria

- Each size the sentry copies (2 MiB, 4 KiB, 256 B) is faster with the new loop on this machine's cores, with the spreads apart.
- The time the lock is held in carboy's cold build falls, with the spreads apart.
- Every build passes. A test on the hypervisor reads a file at every alignment of the file and of the buffer, at lengths around each step of the copy (0 to 16,397 bytes), and checks every byte and the 64 bytes on each side. Another checks every byte of two 2 MiB blocks that a fork's writes copy. Both fail with a copy that is wrong.
- The build is no slower (median).

### Results

Measured with ledgerbook on the machine of [ADR 44w6](../4-data/44w6-a-block-backed-at-a-fault-is-zeroed-after-the-lock.md).

- **The loop, met.** `belljar-step-6w-copy` (the organisation's workspace), batch `20261212T131317-0765`, 10 interleaved runs a cell, at EL0 on the host's cores, the same cores the vCPUs run on. The time of one copy, median (min–max), from memory past the caches; the source is anonymous memory, or a read-only mapping of a file read once before, as the image is:

  | Size | Source | 8 bytes a step | 64 bytes a step |
  |---|---|---|---|
  | 2 MiB | memory | 61.6 µs (61.3–62.7) | 34.2 µs (33.8–34.5), −45 % |
  | 2 MiB | file | 61.7 µs (61.4–62.7) | 34.2 µs (34.1–34.6), −45 % |
  | 4 KiB | memory | 389 ns (385–410) | 311 ns (308–315), −20 % |
  | 4 KiB | file | 390 ns (385–413) | 310 ns (306–315), −20 % |
  | 256 B | memory | 53 ns (52–56) | 35 ns (34–36), −35 % |
  | 256 B | file | 56 ns (55–58) | 35 ns (33–37), −38 % |

  An earlier batch, without the file rows, gave the same (`20261212T130537-830d`).
- **The lock, met, with the spreads apart.** `belljar-step-6w-profile` (belljar's workspace), counts builds of belljar's last commit (`head`) and of this change (`work`), every build's status 0. Batch `20261212T130930-5df9`, 10 interleaved runs a cell: held 3.35 M ticks (3.25–3.52 M) against 3.63 M (3.57–3.78 M), −7.7 %. Batch `20261212T130803-ba13`, 5 runs: 3.41 M (3.31–3.46 M) against 3.68 M (3.63–4.03 M). The wait for the lock fell too, from 8.65 M to 8.27 M ticks, within the noise.
- **Faults, faster.** The ticks spent in faults: 1.18 M (1.14–1.28 M) against 1.33 M (1.30–1.36 M), −11 %, spreads apart (batch `20261212T130930-5df9`). Most of a fork's block copies are made in a fault.
- **A file page's copy, slower, unexplained.** `page_copy_ticks`, which times `copy_file_page` (the copy, the clean of the caches for code, and the change of the entry with its TLB invalidation): 375 k ticks (364–406 k) against 356 k (340–359 k), +5 %, spreads apart, for the same 21,064 copies. A loop that interleaves the loads and the stores was tried (batch `20261212T131050-1d01`) and was no better (+7 %), so the simpler loop is kept. On the host the new loop copies the same 4 KiB 20 % faster, from memory or from a file mapping (above). The rise is 19 k ticks against the 279 k that the lock's hold fell.
- **The build, within the noise.** In the profile's batch: 1,078 ms (1,066–1,148) against 1,080 ms (1,069–1,096). The gate, `belljar-step-6w-gate`, batch `20261212T131211-132a`, all 30 builds passed: 1,100 ms (1,074–1,244) against 1,112 ms (1,082–1,202) before, within the noise, and 1,477 ms (1,439–1,560) on the host. The speed criterion of [ADR k2q7](../4-data/k2q7-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) still holds.
- **Tests, met.** `tests/copies.rs`: both tests pass, and both fail when the 64-byte step stores its last pair 8 bytes short. The workspace's tests pass.

### Not verified

- Why a file page's copy is slower in a world while the same copy is faster on the host.
- Windows and Linux behaviour: the sentry runs only on Hypervisor.framework today. `crosscheck` builds and lints the change for Linux and Windows and runs their tests; no other system runs the sentry.

## Consequences

**Positive**

- Each copy the sentry makes under its lock is shorter, and every caller gains, without a change to any of them.
- The copy is a short file of assembly, in one place.

**Negative**

- The sentry keeps a function the standard library would otherwise give, written in assembly. Its contract is the C one: the ranges do not overlap. A caller that needs overlap uses `memmove`, as Rust's `ptr::copy` does.
- It counts on every address being Normal memory. A device mapping in the sentry's tables would need `memcpy` not to touch it, or a copy of its own.

## Alternatives considered

- **Keep the precompiled `memcpy`.** Rejected: its loop is 1.8 times slower for a 2 MiB block, and the profile puts 10 % of the sentry's samples in it, most under the lock.
- **Copy with SIMD registers (`ldp q`).** Rejected: the sentry is built soft-float so that a call never touches the program's SIMD registers ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)). Using them would mean saving and restoring them around each copy.
- **Rebuild the standard library for the sentry (`-Zbuild-std`) without strict alignment.** Rejected: it needs a nightly toolchain, and the portable Rust `memcpy` it would build is still a loop of 8 bytes a step.
- **Make a fork's block copy after the lock,** as [ADR 44w6](../4-data/44w6-a-block-backed-at-a-fault-is-zeroed-after-the-lock.md) does for a block's zeroing. Not rejected, and not this ADR: the source block is shared, so it must stay unwritten while it is copied, which needs a pin on it and a rule for the space that takes it over. Left as a next step, measured from this ADR's results.
