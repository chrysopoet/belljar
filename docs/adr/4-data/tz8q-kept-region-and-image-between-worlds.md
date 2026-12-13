+++
id = "tz8q"
title = "A kept region and image between worlds"
date = 2026-12-10
needs = ["zyq4", "4757", "2qux", "jup3"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A world leaves no memory behind for the next world on the same platform"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"

[[claims]]
id = "c2"
text = "A world on another image reads that image, after a world on a kept image"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_on_another_image_after_a_kept_one_reads_its_own"

[[claims]]
id = "c3"
text = "After a world faults, the platform runs the next world"
check = "test crates/belljar-hvf/tests/threads.rs::a_thread_that_faults_ends_the_world_with_the_fault"
+++
# ADR tz8q: A kept region and image between worlds

## Context

Decision 1 of [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md) sets the target, as in [ADR jup3](jup3-image-check-once-per-image.md). [ADR jup3](jup3-image-check-once-per-image.md) removed the image check from every world after the first, and measured the start at 0.169 ms median, with the floor named as "mapping and unmapping the 64 MiB region and the image, and loading the program, per world".

The per-world work that remains is in `HvfPlatform::run` (`crates/belljar-hvf/src/mac.rs`), measured with a temporary timing that is not kept (batch of 3 runs of 101 worlds; medians across the runs):

| Step | Median per world |
|---|---|
| Mapping the image file (`mmap`) | 23 µs |
| Allocating the region (`mmap`, anonymous) | 0 µs (lazy) |
| Loading the program and the tables into the region | 7 µs |
| `hv_vm_map` of the region and the image, and the guest's run | 38 to 44 µs |
| `hv_vm_unmap` of both | 24 to 29 µs |

Opening the file and its checks make up the rest of the 0.169 ms. The map and unmap in the VM are about 60% of the start.

Two facts about the kept platform bound the design:
- **`step()` already resets the vCPU.** Before every run it sets the translation registers, the stack pointers, the entry, the status, and every general-purpose register from `X0` to `X30` to zero. A world leaves no register state for the next one. Only memory carries over.
- **The region is mapped RWX into the VM, and the guest can write any page the sentry has mapped in it.** So a world can leave data in its heap, its stack, its program's segments and the sentry's own area. The next world must not read any of it.

Measured on this Mac (Apple M5 Pro, macOS 27.2, a scratch program outside the repository, 201 runs each, median):

| Measure | Median |
|---|---|
| `madvise(MADV_DONTNEED)` of the whole 64 MiB region, nothing touched | 51 µs |
| The same, after 40 pages were touched | 67 µs |
| `madvise(MADV_DONTNEED)` of one 2 MiB block, after 40 pages were touched | 5.5 µs |
| Touching 40 pages again after a discard (zero-fill faults) | 21 µs |

A discard returns a page to zero, so the next touch reads zero. That is the guarantee the next world needs, and it is exact without tracking which pages a world wrote.

## Decision

1. **The platform keeps its region mapped in the VM from its first world on.** The region is mapped once, when the first world runs, and stays mapped until the platform is dropped. Its `Mapping` is owned by the platform, not by a world. (Recommended over mapping per world, which is what the 0.169 ms measures.)

2. **Before each world, the whole region is discarded with `madvise(MADV_DONTNEED)`.** Every page then reads as zero on its next touch. The discard covers the sentry's area, the program's memory, the heap, the stack and the warm reserve. This is the only reset of memory between worlds. (Recommended over a memory clear of 64 MiB, which costs more, and over tracking the pages each world wrote, which would need the sentry to report its watermarks; that is a later step, where the gain is measured, see Consequences.)

3. **The discard and ADR zyq4's decision 5 agree.** ADR zyq4 says a world's warm memory is all given back when the world ends. A discard between worlds gives all of it back at that point, so no world keeps memory from another.

4. **The image is kept mapped in the VM while the next world uses the same image.** The platform keeps one image: its identity (ADR jup3, decision 2), its file mapping and its VM mapping. A world on the same image, identified as in ADR jup3, reuses them. A world on another image unmaps the kept image from the VM, drops its mapping, and maps the new one, after the check of ADR jup3. (Recommended over keeping one mapping per image, which would hold many 22 MB mappings at once and needs a bound it does not need: a world normally uses one image.)

5. **The give-back of ADR 4757 is unchanged,** and it works on the kept mapping: a block given back is unmapped and mapped again in the VM as it is now.

6. **Errors leave the platform usable.** A world that ends in an error (a guest fault, a refused call) keeps the region mapped. The next world discards it first, as in decision 2, so an error never leaves memory behind.

7. **The region's memory is zero for every world, which is a test.** A test world writes a marker into its stack, its heap, its program's data and the sentry's area; a second world on the same platform reads those addresses and counts the non-zero bytes. The second world must count zero. This test fails if the discard is removed.

### What is measured

Ledgerbook, the start spec of `measurements/belljar/step-4b2/start.toml` (release build, the smallest program, 101 worlds, 5 runs), before and after.

## Consequences

**Positive**
- The start is measured against the gate, and the work has its floor stated: the discard, plus the page faults of what each world touches.
- Memory of one world cannot be read by the next, by a test that fails without the discard.

**Negative**
- The gate of 1.2 µs is **not met** by this step. The discard of the whole region costs about 50 µs in every world, even one that touched nothing. The start is expected to fall from 0.169 ms to about 0.1 ms, which is the discard plus the faults of the pages the world touches. The measured result is recorded in the PR and in ledgerbook.
- A world that touches many pages pays a zero-fill fault for each one, about 0.5 µs a page (measured above). That cost was already paid before, since each world used a fresh region.

**The floor, and what would lower it.** The remaining cost is the discard's walk over 64 MiB. Two later steps could lower it, each measured with ledgerbook before it is built:
- a discard of only the ranges the sentry used, from its watermarks (the lowest mapping it placed and the top of its `brk`), which would cut the discard to a few 2 MiB blocks, about 5 µs each;
- the sentry's own area, which is 2 MiB, discarded as one block.

Neither is built here. Each needs the sentry to report its watermarks, and that is an ADR of its own.

## Alternatives considered

- **Clear the region with a memory fill before each world.** Exact and simple, and about 64 MiB of writes a world: milliseconds. Rejected.
- **Track each page a world wrote, from the guest's faults.** Exact, but the faults are not reported to the host, and the sentry would have to record its own writes. Rejected for this step; the watermark route above is the later one.
- **Map a fresh region per world, as now.** Measured: 0.169 ms. Rejected as the way forward.
- **Keep the VM's mapping and skip the discard.** Leaks one world's memory into the next. Rejected: decision 7's test would fail.
