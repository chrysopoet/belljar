+++
id = "8mp5"
title = "A fresh zeroed region per world, kept image"
date = 2026-12-10
needs = ["zyq4", "4757", "jup3", "tz8q"]
amends = ["tz8q"]
supersedes = []

[[claims]]
id = "c1"
text = "A world leaves no memory behind for the next world on the same platform"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"

[[claims]]
id = "c2"
text = "A world on another image unmaps the kept image and reads its own"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_on_another_image_after_a_kept_one_reads_its_own"
+++
# ADR 8mp5: A fresh zeroed region per world, kept image

## Context

[ADR tz8q](tz8q-kept-region-and-image-between-worlds.md) decided to keep the region mapped in the VM between worlds, and to discard it before each world with `madvise(MADV_DONTNEED)`, so that every page reads as zero. Its decision 2 and its decision 7 rest on that discard zeroing memory.

**That premise is false on macOS.** Measured with a scratch program outside the repository (`macOS 27.2`, Apple M5 Pro): a 2 MiB private anonymous mapping was written with `0xAB` over 4096 bytes, then `madvise(MADV_DONTNEED)` was called, and the 4096 bytes were read back. All 4096 were still `0xAB` (`madvise` returned 0). A second round, with `0xCD`, behaved the same. On macOS, `MADV_DONTNEED` is a hint, not a discard. Linux's meaning does not hold.

The test that ADR tz8q added for decision 7 (`a_world_leaves_no_memory_for_the_next_one`) failed on the discard: the reading world counted 12288 non-zero bytes, all three of the writer's markers.

## Decision

1. **The image stays mapped in the VM between worlds, as ADR tz8q decided (its decision 4).** The platform keeps one image, identified as in [ADR jup3](jup3-image-check-once-per-image.md), and unmaps it only when a world uses another image. This is unchanged, and it is where the saving comes from: the image's file mapping and its VM mapping cost about 40 µs a world.

2. **Each world maps a fresh region, and unmaps it when the world ends.** A new anonymous mapping is zero when it is made, so no world reads what another wrote, and the reset is exact by construction, without tracking. This supersedes ADR tz8q's decisions 1, 2 and 7. Decision 3 of ADR tz8q (no memory carries between worlds, as ADR zyq4's decision 5 says of warm memory) still holds, and is kept by this decision.

3. **The guarantee is tested.** `a_world_leaves_no_memory_for_the_next_one` (`tests/hypervisor.rs`) writes markers into a world's stack, heap and data, then a second world counts the non-zero bytes at the same addresses. It must count zero. It guards against a future reuse of the region that does not zero it.

4. **A reuse of the region needs a reset that zeroes, and an ADR.** A later step may keep the region, to lower the start. It must zero the memory the previous world could have written, exactly, and it must do so with a method that zeroes on the host where it runs. Candidates, each to be measured before it is built: the sentry's watermarks (the lowest mapping it placed and the top of its `brk`), with a fill of those ranges, and a remap of the region's pages through the VM (unmap, `mmap` with `MAP_FIXED`, map). The second is what this decision does, at the cost measured below.

### Measured

Ledgerbook, the start spec `measurements/belljar/step-4b2/start.toml` (release build, the smallest program, 101 worlds per run, 5 runs per batch; the figure is the median of a world's start, in nanoseconds):

| Version | Batch | Median of a world's start | Range of the 5 runs |
|---|---|---|---|
| ADR jup3, a new region and image each world, the image checked once | `20261210T105500-8dd7` | 169 µs | 163 to 196 µs (the earlier pass) |
| This decision: the image kept, a fresh region each world | `20261210T110319-ca9f` | **104 µs** | 100.5 to 131 µs |

The first world of a process costs about 7 ms in both (`first_ns`, the VM's first use); it is reported apart. The image check alone, which ADR jup3 removed from every world after the first, is 3.43 ms (`20261210T105337-457d`).

The temporary timing of the steps of a world (removed, not kept) gave, per world: mapping the image 23 µs, loading the program 7 µs, mapping the region and the image into the VM with the run 38 to 44 µs, unmapping both 24 to 29 µs. With the image kept, the image's two VM calls and its file mapping are gone; what remains is the region's map and unmap, its zero-fill faults, the load and the run.

### The gate

ADR zyq4, decision 1, sets a world's reset of a kept VM at about 1.2 µs. **It is not met.** The start is 104 µs. The floor of a fresh region is the VM's map and unmap of 64 MiB, plus the faults of the pages a world touches (measured in ADR tz8q: about 0.5 µs a page, 21 µs for 40 pages). That floor stands until a reset that zeroes exactly, and is measured cheaper than a remap, is built (decision 4). The gate stays, and is not restated.

## Consequences

**Positive**
- The start is 38% lower than ADR jup3's, measured in ledgerbook, with the same zero-memory guarantee.
- The memory guarantee is exact, by construction, and a test guards it.

**Negative**
- The gate of 1.2 µs is missed by about 90 times. The start is dominated by the region's VM map and unmap.
- ADR 8mp5's approved decisions 1, 2 and 7 are superseded, and its measured discard figures are not a reset. They stay in ADR tz8q as the record of what was tried.

## Alternatives considered

- **Keep the region and discard it, as ADR tz8q decided.** Rejected: macOS does not zero the pages, measured above, so a world reads the previous world's memory.
- **Keep the region and fill it with zeros before each world.** Exact, and the fill is proportional to the region: 64 MiB of writes, about a millisecond or more a world. Rejected for now. A fill of only the ranges a world could have written is the later step (decision 4).
- **Keep the region and rely on the sentry's zeroing of what it hands out.** The arena zeroes the memory it hands out (ADR 4757), but the program's segments, its bss and the stack are not handed out by the arena. So residue would remain in them. Rejected.
- **Map a fresh region and the image each world, as ADR jup3 did.** Measured at 169 µs. Rejected: keeping the image is free of the zero guarantee's cost and saves 40 µs.
