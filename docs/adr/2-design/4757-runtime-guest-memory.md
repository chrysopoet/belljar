+++
id = "4757"
title = "Runtime guest memory: a heap and mappings"
date = 2026-12-10
needs = ["4bc4", "zyq4", "pk2y", "55nn", "sym3", "jf7t"]
amends = ["zyq4"]
supersedes = []

[[claims]]
id = "c1"
text = "brk grows with zeroed memory, shrinks, and refuses a change it cannot give"
check = "test crates/belljar-linux/src/heap.rs::brk_grows_zeroed_and_shrinks_and_refuses_what_it_cannot_give"

[[claims]]
id = "c2"
text = "brk does not grow over a mapping"
check = "test crates/belljar-linux/src/heap.rs::brk_does_not_grow_over_a_mapping"

[[claims]]
id = "c3"
text = "A new anonymous mapping reads as zero, even over bytes an earlier mapping left"
check = "test crates/belljar-linux/src/heap.rs::a_new_mapping_is_zero_even_over_old_bytes"

[[claims]]
id = "c4"
text = "Memory freed by munmap is reused zeroed by the next mapping"
check = "test crates/belljar-linux/src/heap.rs::munmap_frees_pages_and_the_next_mapping_reuses_them_zeroed"

[[claims]]
id = "c5"
text = "munmap splits a span when the range lies in the middle of it"
check = "test crates/belljar-linux/src/heap.rs::munmap_in_the_middle_splits_a_span"

[[claims]]
id = "c6"
text = "munmap refuses a misaligned address and a range outside the arena"
check = "test crates/belljar-linux/src/heap.rs::munmap_refuses_a_misaligned_address_and_a_range_outside_the_window"

[[claims]]
id = "c7"
text = "madvise releases the whole blocks of a range, zeroes its partial edges, and keeps the mapping"
check = "test crates/belljar-linux/src/heap.rs::madvise_releases_whole_blocks_zeroes_the_edges_and_keeps_the_mapping"

[[claims]]
id = "c8"
text = "mprotect succeeds on a mapped range and refuses a misaligned or unmapped one"
check = "test crates/belljar-linux/src/heap.rs::mprotect_checks_the_range_is_mapped"

[[claims]]
id = "c9"
text = "mmap refuses what the arena does not support, with its own errors"
check = "test crates/belljar-linux/src/heap.rs::mmap_refuses_what_is_not_supported_with_its_own_error"

[[claims]]
id = "c10"
text = "A freed block given back reads as zero when it is mapped again"
check = "test crates/belljar-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claims]]
id = "c11"
text = "A world keeps 64 MiB of warm memory before any is given back"
check = "test crates/belljar-hvf/tests/heap.rs::the_warm_reserve_of_a_world_is_64_mib"

[[claims]]
id = "c12"
text = "A call whose length overflows is an errno, not a panic"
check = "test crates/belljar-linux/src/heap.rs::a_huge_length_is_an_errno_and_not_a_panic"
+++
# ADR 4757: Runtime guest memory: a heap and mappings

## Context

Step 4a ([ADR 55nn](55nn-step-4a-a-static-program-reads-an-image.md), [ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)) answers the file calls from the image and forwards every other call to the host, which refuses it as unknown. So a program that allocates memory cannot run: `brk`, `mmap` and `munmap` are refused.

The memory of a world is one VM mapping, the 64 MiB region at `REGION_BASE` (`belljar-hvf/src/layout.rs`), mapped once at start (`mac.rs`, `hv_vm_map`). The program's part is `PROGRAM`, from its segments' base to the region's end, and its stack sits at the top. Nothing maps guest memory while a world runs. The sentry's `GuestMemory` answers only the program's range and the image.

[ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md) decided what the memory must do: freed memory kept warm up to a reserve of 64 MiB, given back above it in 2 MiB blocks with `MADV_FREE_REUSABLE` after 250 ms free, all given back when the world ends, and zeroed on hand-out (decisions 5 and 7). Its gates for memory are in the step 4 row of "What this adds to the plan". This ADR is the design that lets a program allocate, and that makes those gates measurable. It is step 4b-1 of [ADR 4bc4](../1-product/4bc4-belljar-product.md)'s plan.

Measured on 2026-12-10 (this Mac, Apple M5 Pro): a whole read of `ws-100000` takes a median 15.5 ms ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)), and a 64 MiB image adds 0 bytes of footprint (batch `20261210T015318-e871`). Both must still hold after this change.

## Decision

1. **The heap and the anonymous mappings live inside the program's part of the region.** No caller-facing port changes: `Platform`, `Boundary` and `World` keep their shape. The sentry allocates pages from an arena, `[heap_base, heap_limit)`, where `heap_base` is the first 4 KiB page after the program's loaded segments and `heap_limit` leaves 1 MiB of the region for the stack, the arguments and the auxiliary vector. The host writes both in the control block, after the magic, the image's base and length (new words at `CONTROL + 24` and `CONTROL + 32`). The arena is 4 KiB pages, as Linux programs expect, and a bitmap holds which are in use. The bitmap is fixed in the sentry's memory, with no allocator in the sentry.

2. **Calls the sentry answers, and their errors.** `brk` grows and shrinks the program break within the arena. `mmap` answers anonymous private mappings, with a hint address or without one, and refuses a file mapping with `ENODEV`: a mapping of an image file is decision 9 of [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), a later step (4b-1b below). `munmap` frees the pages of a range that lies in the arena. `mprotect` answers `0` when the range is mapped and the protection is the one it has, and `ENOSYS` for any other change: enforcing protection is not built, and a request that would be silently ignored is refused instead. `madvise` answers `MADV_NORMAL` with `0`; `MADV_DONTNEED` and `MADV_FREE` free the pages of the range; any other advice is `EINVAL`. A call outside the arena is `EINVAL` (`brk`: the old break is kept) or `ENOMEM`, as Linux gives.

3. **Zeroed on hand-out.** Every page the sentry gives a program is zeroed first, whether it is new, freed by `munmap` or by `madvise`, or given back to the host and mapped again. A program sees zero bytes in any page it did not write since it was handed out. The zeroing is `dc zva` or a plain store loop, measured in the gates below; a warm page costs about 72 ns (ADR zyq4, decision 7).

4. **Whole 2 MiB blocks are given back to the host above a warm reserve.** The reserve is 64 MiB per world (the owner's choice of 2026-12-10, ADR zyq4, decision 5); the host passes it in the control block, and the default is that value. When a 2 MiB-aligned block of the arena is entirely free and the warm free memory of the world exceeds the reserve, and the block has stayed free for 250 ms (ADR zyq4, decision 5), the sentry asks the host to give the block back, with a new call `hvc #3` that carries the block's address and length. The sentry reads the guest counter at each arena call, so the hold is checked when the program next calls; the world's end gives back everything. The host unmaps that range from the VM, marks its host pages `MADV_FREE_REUSABLE`, and maps the same pages again, so the footprint drops and the next use faults in fresh pages. The sentry zeroes a block as decision 3 says, so the host need not zero it.

   **Consequence of the reserve:** the heap is about 61 MiB, below the 64 MiB reserve, so in a default world nothing is given back during the run. A program that frees memory keeps it warm (the 64 MiB loop stays cheap); memory is given back when the world ends, as ADR zyq4 already says. The gate "a freed 2 MiB block brings the footprint back" is therefore measured with the reserve set to 0 through the host's constructor for measurements and tests, which exercises the mechanism; the default world is measured as it runs. This is the reserve's own rule applied to a region smaller than it. It is not a new decision, but it means the default world never gives memory back mid-run, and the owner should know that.

5. **Ports and contracts.** The release call is an internal call from the sentry to the host of one adapter (`belljar-hvf`), like the ring and the file calls, not a caller port. The fake platform (`belljar-testkit`) has no guest to run, so it has no release call; the contract every `Platform` passes is unchanged: a world runs its program, and what it reads and writes is what it wrote. The zeroing and the release are tested on macOS with the real hypervisor, in the local 5-minute group.

6. **Image files are not mapped yet.** A guest `mmap` of an image file is refused with `ENODEV` (decision 2). Mapping image pages into the guest needs guest page tables at 4 KiB granularity, which the sentry does not yet build (its tables are 2 MiB blocks). It is planned as step 4b-1b with its own ADR, and the gate "1000 MiB of image files mapped adds under 2 MiB" moves there, not here.

7. **Limits of the sentry's memory, stated.** No `mremap`, no `MAP_FIXED`, no `MAP_SHARED`, no `MAP_GROWSDOWN`: each answers `ENOSYS` or `EINVAL` as decision 2 says. A program that needs them fails with the error, and does not see wrong memory.

## Consequences

**Positive**
- A program that allocates runs in a world: `malloc`-style use of `brk` and `mmap` is answered from the arena.
- The memory gates of ADR zyq4 become measurable, and each has a program that checks it.

**Negative**
- The sentry grows: a bitmap of about 15,000 pages, and the allocator. Its code runs on every allocation; first-fit over the bitmap is bounded by the arena's size, which is fixed.
- A world's reserve is an adapter setting, not a sentry one, so the sentry's rules are the same on every platform and the reserve differs only where the hypervisor gives memory back.
- Image files cannot be mapped until 4b-1b. A program that maps a large image file fails, rather than running slowly.

## Alternatives considered

- **A new caller port to map and unmap guest ranges while running.** It would change `Platform`'s contract for every adapter, and the caller has no part in guest memory. Rejected: the release is internal to the adapter, so the caller-facing ports keep their shape.
- **Map the whole arena on demand, from the host.** Each allocation would be a host call. A host call costs about 0.8 to 2 µs, and the 64 MiB loop gate allows 1 ms per loop. Rejected.
- **A guest allocator with a free list of ranges instead of a bitmap.** Faster for large ranges, but it has a variable size and needs a bounded table, which the sentry does not have. The bitmap is fixed in size and simple to check. Revisit when a measured program's allocation is slow.
- **Release every freed block at once.** Gives the memory back sooner, but makes the 64 MiB loop pay the host's remap each time: 4.09 ms per 64 MiB against 0.33 ms kept warm (ADR zyq4, decision 5). Rejected.
- **Enforce `mprotect`.** Needs per-page permissions in the guest tables, which are 2 MiB blocks. Refused for now (decision 2), not silently ignored.
