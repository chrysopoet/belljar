+++
id = "tu5k"
title = "Step 5a: image file mappings with no copy"
date = 2026-12-10
needs = ["zyq4", "55nn", "4757", "2qux", "tz8q", "rncn", "rjer"]
amends = ["4757", "rjer"]
supersedes = []

[[claims]]
id = "c1"
text = "A read-only mapping of an image file gives the file's bytes at their address in the image, with the rest of the last page zero, and the file is in the read set"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claims]]
id = "c2"
text = "munmap, read-only mprotect and madvise on an image mapping succeed, and a writable mprotect of it is ENOSYS"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claims]]
id = "c3"
text = "A writable mapping, a mapping past the file's last page, and a small file's mapping are copies in memory"
check = "test crates/belljar-linux/tests/filemap.rs::a_mapping_that_cannot_be_the_image_is_a_copy"

[[claims]]
id = "c4"
text = "A mapping of a file whose last page is not zero is a copy whose tail reads as zero"
check = "test crates/belljar-linux/tests/filemap.rs::a_large_file_whose_last_page_is_not_zero_is_a_copy"

[[claims]]
id = "c5"
text = "Each refused file mapping answers its own errno"
check = "test crates/belljar-linux/tests/filemap.rs::what_a_file_mapping_refuses_has_its_own_errno"

[[claims]]
id = "c6"
text = "A mapping of a file the layer has not written is the image's address after the layer has changed other files, and a mapping of a written file is a copy"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claims]]
id = "c7"
text = "Random memory calls give an arena address or an errno and never panic"
check = "test crates/belljar-linux/tests/properties.rs::random_memory_calls_give_arena_addresses_or_errnos_and_never_panic"

[[claims]]
id = "c8"
text = "Mapping a tree and reading it give the same bytes and sum"
check = "test crates/belljar-hvf/tests/filemap.rs::mapping_and_reading_give_the_same_bytes"
+++
# ADR tu5k: Step 5a: image file mappings with no copy

## Context

[ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 9, asks that a guest's `mmap` of an image file points at the image's pages, with no copy. Its row for step 5 sets the criterion: mapping 1000 MiB of image files adds under 2 MiB of footprint, and a warm read of them takes no longer than with `read`. [ADR 4757](../2-design/4757-runtime-guest-memory.md) refuses every file mapping with `ENODEV`. `git` maps its packs and its index, and `rustc` its libraries, so step 5 needs it.

What is already there (checked 2026-12-10):

- The image is mapped at `0x8000_0000` in the world, read-only, and the program can read all of it at EL0 ([ADR 55nn](../2-design/55nn-step-4a-a-static-program-reads-an-image.md)'s layout). A mapping that points into it exposes nothing new.
- carboy starts a file of 16 KiB or more on a 16 KiB boundary (carboy's ADR 0005), and since carboy's ADR 0014 the rest of its last 4 KiB page is zero. Images made before carboy's ADR 0014 do not have the zeros.
- The program's own memory is 64 MiB, so a copy of 1000 MiB is not possible at all.

## Decision

1. **A read-only mapping of an image file is the file's address in the image.** `mmap` with a descriptor of a file, `MAP_PRIVATE` or `MAP_SHARED`, and `PROT_READ`, gives the address of the file's bytes in the image plus the offset, when all of these hold: the world is sealed, or its layer has had no change; the file starts on a 4 KiB boundary; the offset is a multiple of 4 KiB (else `EINVAL`, as on Linux); the mapping ends within the file's last 4 KiB page; and the rest of that page is zero, which the sentry checks by reading it. Nothing is allocated and nothing is copied. The read set records the file as read.
2. **Any other mapping of a file is a copy:** a small file, a file of an older image, a file the layer changed, a mapping with `PROT_WRITE`, or one past the file's last page. The sentry takes anonymous pages from the arena ([ADR 4757](../2-design/4757-runtime-guest-memory.md)) and copies the file's bytes into them; the rest reads as zero. A copy is writable even when `PROT_READ` alone was asked: a write changes only the program's own copy, as `MAP_PRIVATE` would after its copy on write, where Linux would fault. This is documented as a platform difference.
3. **What stays refused,** each with its own errno: `MAP_FIXED` and `PROT_EXEC` on a file (`ENOSYS`, until dynamic programs need them in a later step), a folder (`ENODEV`), a descriptor that is not open (`EBADF`), a length of 0 (`EINVAL`).
4. **`munmap`, `mprotect` and `madvise` on the image's range** answer 0: `munmap` frees nothing, `mprotect` to `PROT_READ` changes nothing, and `madvise` leaves the bytes as they are, which is what Linux shows of a file's unchanged pages. `mprotect` with `PROT_WRITE` there is `ENOSYS`.
5. **The memory port says where the image is:** `Memory` gains the guest address of bytes in the image, and the image's range, so the decisions stay in `belljar-linux` and both the guest's memory and the test memory answer them. The default answers none, so a memory that does not say gives copies.
6. **ADR rjer measured the wrong tree, and is amended here.** In ADR zyq4, `ws-1m` is carboy's tree of 1,000 files of 1 MiB (carboy's ADR 0004 names the trees), not `ws-1000000`. ADR rjer's figures stand, as the read of `ws-1000000`; the criterion it named is measured here, on `ws-1m`.
7. **The read criterion holds for a world after the first in a process, and is recorded, not met, for a fresh process.** A process that keeps belljar keeps the image mapped between worlds ([ADR tz8q](tz8q-kept-region-and-image-between-worlds.md)), which is how another product uses it; the first world of a fresh process pays the hypervisor's first mapping of the image's pages (ADR zyq4, decision 9's first pass). Both are recorded below.

### Results

Measured with ledgerbook in belljar's workspace, 5 runs a cell after a warm-up, warm page cache, on `ws-1m` (1,000 files of 1 MiB, an image of 1,048,739,840 bytes); specs in the organisation's `measurements/belljar/step-5a/`.

**Footprint** (`belljar-step-5a-footprint`, batch `20261210T173822-06fe`, `examples/footprint.rs --map-files`): mapping every file of the image adds a median of **0 bytes** (0 to 0), against the criterion of under 2 MiB. **Met.** Reading them into one buffer of 1 MiB adds 0 bytes too: the buffer is warm from the first world. A copy of the mapped files is not possible at all, since the program's memory is 64 MiB.

**Warm read, in one world** (`belljar-step-5a-speed`, batch `20261210T173833-352b`, the second pass of `map_files`, every word of every file summed): by mapping 2,788,082 ticks (2,783,977 to 2,813,784), by `read` 3,485,376 (3,484,272 to 3,488,541), so mapping takes 0.80 of the read's time, and the spreads do not overlap. The criterion asked for no longer. **Met.**

**Against the host** (`belljar-step-5a-ws-1m-host`, batch `20261210T174044-068c`, the host doing the same work, `examples/host_read.rs`; the world's first pass; the five cells give the same sum):

| Cell | Median | Spread | Against the host |
|---|---|---|---|
| host | 177.2 ms | 175.8 to 179.3 | 1 |
| A later world, by mapping | 116.3 ms | 116.2 to 116.5 | 0.66 |
| A later world, by `read` | 145.6 ms | 145.5 to 145.8 | **0.82: met** |
| A fresh process, by mapping | 186.1 ms | 184.8 to 189.6 | 1.05 |
| A fresh process, by `read` | 228.3 ms | 227.6 to 228.6 | 1.29: over 1.25 |

Tests: the random calls of `belljar-linux/tests/properties.rs` now include the memory calls, so `mmap` with random descriptors and offsets never panics; `belljar-linux/tests/filemap.rs` (a read-only mapping of a large file is in the image, from an offset, for `MAP_PRIVATE` and `MAP_SHARED`, and `munmap`, `madvise` and `mprotect` there; writable, past the last page and small files are copies with Linux's zeros; a last page that is not zero is a copy; each refusal's errno) `a_mapping_after_a_change_is_a_copy_through_the_layer`, and on the hypervisor `belljar-hvf/tests/filemap.rs` (`map_files` gives the same bytes and sum by mapping as by reading, over large and small files). The `heap` program's check of a file mapping now expects `EBADF` for a descriptor that is not open, where it expected `ENODEV`.

## Consequences

- `git`'s packs and `rustc`'s libraries can be mapped at no cost to a world's memory, and read faster than by `read`.
- A small file's mapping is a copy, writable even when it was asked read-only. A program that writes to it changes only its own pages; on Linux it would fault. This is a documented difference.
- A fresh process's first world reads `ws-1m` 1.29 times slower than the host by `read`, because the hypervisor maps the image's pages on their first touch. A product that runs one world per process pays it; one that keeps belljar does not. A read-ahead of the image's pages into the VM before the program runs is the way to remove it, and goes to the deferred ADR.
- An image made before carboy's ADR 0014 gives copies for files whose last page is not zero.
- The program can already read the whole image (ADR 55nn's layout), so a mapping exposes nothing new; the read set records the file a mapping names.
- **Not verified:** Linux and Windows (the hypervisor adapter is macOS only; crosscheck runs the `belljar-linux` tests on Linux and under Wine).

## Alternatives considered

- **Page tables of 4 KiB pages for each mapping**, at an address the program chooses. It is what `MAP_FIXED` will need, but it charges a world 2 MiB of tables per 1000 MiB mapped, which is the criterion's whole budget. Deferred to the step that needs `MAP_FIXED`.
- **Refusing a read-only copy, as ADR 4757 refuses a protection it does not enforce.** `git` maps small files read-only, so the refusal would stop it. Rejected; the difference is documented instead.
