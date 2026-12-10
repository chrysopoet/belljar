---
number: 0010
title: "Runtime guest memory: a heap and anonymous mappings inside the sentry's region, zeroed on hand-out, and whole 2 MiB blocks given back to the host above a warm reserve"
type: piece
status: Approved
date: 2026-12-10
amends: [0004]
needs: [0001, 0004, 0006, 0007, 0008, 0009]
---
# ADR 0010: Runtime guest memory: a heap and anonymous mappings inside the sentry's region, zeroed on hand-out, and whole 2 MiB blocks given back to the host above a warm reserve

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options.

## Context

Step 4a ([ADR 0007](0007-step-4a-a-static-program-reads-an-image.md), [ADR 0009](0009-step-4a-the-walk-meets-its-gate.md)) answers the file calls from the image and forwards every other call to the host, which refuses it as unknown. So a program that allocates memory cannot run: `brk`, `mmap` and `munmap` are refused.

The memory of a world is one VM mapping, the 64 MiB region at `REGION_BASE` (`belljar-hvf/src/layout.rs`), mapped once at start (`mac.rs`, `hv_vm_map`). The program's part is `PROGRAM`, from its segments' base to the region's end, and its stack sits at the top. Nothing maps guest memory while a world runs. The sentry's `GuestMemory` answers only the program's range and the image.

[ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) decided what the memory must do: freed memory kept warm up to a reserve of 64 MiB, given back above it in 2 MiB blocks with `MADV_FREE_REUSABLE` after 250 ms free, all given back when the world ends, and zeroed on hand-out (decisions 5 and 7). Its gates for memory are in the step 4 row of "What this adds to the plan". This ADR is the design that lets a program allocate, and that makes those gates measurable. It is step 4b-1 of [ADR 0001](0001-belljar-product.md)'s plan.

Measured on 2026-12-10 (this Mac, Apple M5 Pro): a whole read of `ws-100000` takes a median 15.5 ms ([ADR 0009](0009-step-4a-the-walk-meets-its-gate.md)), and a 64 MiB image adds 0 bytes of footprint (batch `20261210T015318-e871`). Both must still hold after this change.

## Decision

1. **The heap and the anonymous mappings live inside the program's part of the region.** No caller-facing port changes: `Platform`, `Boundary` and `World` keep their shape. The sentry allocates pages from an arena, `[heap_base, heap_limit)`, where `heap_base` is the first 4 KiB page after the program's loaded segments and `heap_limit` leaves 1 MiB of the region for the stack, the arguments and the auxiliary vector. The host writes both in the control block, after the magic, the image's base and length (new words at `CONTROL + 24` and `CONTROL + 32`). The arena is 4 KiB pages, as Linux programs expect, and a bitmap holds which are in use. The bitmap is fixed in the sentry's memory, with no allocator in the sentry.

2. **Calls the sentry answers, and their errors.** `brk` grows and shrinks the program break within the arena. `mmap` answers anonymous private mappings, with a hint address or without one, and refuses a file mapping with `ENODEV`: a mapping of an image file is decision 9 of [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), a later step (4b-1b below). `munmap` frees the pages of a range that lies in the arena. `mprotect` answers `0` when the range is mapped and the protection is the one it has, and `ENOSYS` for any other change: enforcing protection is not built, and a request that would be silently ignored is refused instead. `madvise` answers `MADV_NORMAL` with `0`; `MADV_DONTNEED` and `MADV_FREE` free the pages of the range; any other advice is `EINVAL`. A call outside the arena is `EINVAL` (`brk`: the old break is kept) or `ENOMEM`, as Linux gives.

3. **Zeroed on hand-out.** Every page the sentry gives a program is zeroed first, whether it is new, freed by `munmap` or by `madvise`, or given back to the host and mapped again. A program sees zero bytes in any page it did not write since it was handed out. The zeroing is `dc zva` or a plain store loop, measured in the gates below; a warm page costs about 72 ns (ADR 0004, decision 7).

4. **Whole 2 MiB blocks are given back to the host above a warm reserve.** The reserve is 64 MiB per world (the owner's choice of 2026-12-10, ADR 0004, decision 5); the host passes it in the control block, and the default is that value. When a 2 MiB-aligned block of the arena is entirely free and the warm free memory of the world exceeds the reserve, and the block has stayed free for 250 ms (ADR 0004, decision 5), the sentry asks the host to give the block back, with a new call `hvc #3` that carries the block's address and length. The sentry reads the guest counter at each arena call, so the hold is checked when the program next calls; the world's end gives back everything. The host unmaps that range from the VM, marks its host pages `MADV_FREE_REUSABLE`, and maps the same pages again, so the footprint drops and the next use faults in fresh pages. The sentry zeroes a block as decision 3 says, so the host need not zero it.

   **Consequence of the reserve:** the heap is about 61 MiB, below the 64 MiB reserve, so in a default world nothing is given back during the run. A program that frees memory keeps it warm (the 64 MiB loop stays cheap); memory is given back when the world ends, as ADR 0004 already says. The gate "a freed 2 MiB block brings the footprint back" is therefore measured with the reserve set to 0 through the host's constructor for measurements and tests, which exercises the mechanism; the default world is measured as it runs. This is the reserve's own rule applied to a region smaller than it. It is not a new decision, but it means the default world never gives memory back mid-run, and the owner should know that.

5. **Ports and contracts.** The release call is an internal call from the sentry to the host of one adapter (`belljar-hvf`), like the ring and the file calls, not a caller port. The fake platform (`belljar-testkit`) has no guest to run, so it has no release call; the contract every `Platform` passes is unchanged: a world runs its program, and what it reads and writes is what it wrote. The zeroing and the release are tested on macOS with the real hypervisor, in the local 5-minute group.

6. **Image files are not mapped yet.** A guest `mmap` of an image file is refused with `ENODEV` (decision 2). Mapping image pages into the guest needs guest page tables at 4 KiB granularity, which the sentry does not yet build (its tables are 2 MiB blocks). It is planned as step 4b-1b with its own ADR, and the gate "1000 MiB of image files mapped adds under 2 MiB" moves there, not here.

7. **Limits of the sentry's memory, stated.** No `mremap`, no `MAP_FIXED`, no `MAP_SHARED`, no `MAP_GROWSDOWN`: each answers `ENOSYS` or `EINVAL` as decision 2 says. A program that needs them fails with the error, and does not see wrong memory.

## Consequences

**Positive**
- A program that allocates runs in a world: `malloc`-style use of `brk` and `mmap` is answered from the arena.
- The memory gates of ADR 0004 become measurable, and each has a program that checks it.

**Negative**
- The sentry grows: a bitmap of about 15,000 pages, and the allocator. Its code runs on every allocation; first-fit over the bitmap is bounded by the arena's size, which is fixed.
- A world's reserve is an adapter setting, not a sentry one, so the sentry's rules are the same on every platform and the reserve differs only where the hypervisor gives memory back.
- Image files cannot be mapped until 4b-1b. A program that maps a large image file fails, rather than running slowly.

## Alternatives considered

- **A new caller port to map and unmap guest ranges while running.** It would change `Platform`'s contract for every adapter, and the caller has no part in guest memory. Rejected: the release is internal to the adapter, so the caller-facing ports keep their shape.
- **Map the whole arena on demand, from the host.** Each allocation would be a host call. A host call costs about 0.8 to 2 µs, and the 64 MiB loop gate allows 1 ms per loop. Rejected.
- **A guest allocator with a free list of ranges instead of a bitmap.** Faster for large ranges, but it has a variable size and needs a bounded table, which the sentry does not have. The bitmap is fixed in size and simple to check. Revisit when a measured program's allocation is slow.
- **Release every freed block at once.** Gives the memory back sooner, but makes the 64 MiB loop pay the host's remap each time: 4.09 ms per 64 MiB against 0.33 ms kept warm (ADR 0004, decision 5). Rejected.
- **Enforce `mprotect`.** Needs per-page permissions in the guest tables, which are 2 MiB blocks. Refused for now (decision 2), not silently ignored.

## Open questions

None. The decisions above answer the questions raised by ADR 0004's step 4 row for memory: the hold is its 250 ms (decision 4), the reserve its 64 MiB, and image mapping moves to step 4b-1b (decision 6).
