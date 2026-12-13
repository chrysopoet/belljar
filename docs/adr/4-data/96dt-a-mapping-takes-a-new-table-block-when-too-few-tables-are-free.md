+++
id = "96dt"
title = "A mapping takes a table block when needed"
date = 2026-12-12
needs = ["7mfs", "me7t", "k9k5"]
amends = ["7mfs"]
supersedes = []

[[claims]]
id = "c1"
text = "A mapping that needs more table entries than are free takes a new table block and shows the file without a copy"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block"
+++
# ADR 96dt: A mapping takes a table block when needed

## Context

[ADR 7mfs](7mfs-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) names an image file's pages in level 3 tables, which come from pool blocks cut into 512 tables each. Before a mapping writes its entries, `reserve_l3` makes sure that the tables it needs can be had. Past the limit of 64 table blocks, a mapping is a copy. ADR 7mfs lists that limit as not verified.

**The defect.** `reserve_l3` grew the free tables by taking one table and giving it back, expecting the take to cut a new block. `take_l3` cuts a block only when no table is free. When some tables were free, but fewer than the mapping needed, the take handed out a free table, the count did not grow, and `reserve_l3` gave up. The mapping then fell back to a copy of every page, under the sentry's lock, with one table block in use of the 64 allowed.

**Found** on 2026-12-12, while looking for the `memcpy` that a profile of the sentry ([ADR v64m](../6-quality/v64m-a-worlds-program-counters-sampled-for-a-profile.md)) showed as the largest work under the lock after [ADR k9k5](k9k5-a-move-between-address-spaces-copies-only-the-spans-in-use.md). A diagnostic build, thrown away after, counted why each image copy was made. Of carboy's cold build's 41 copies, 36 were small files the image does not start on a page (175,800 bytes in all). The other 5 were fixed mappings of about 107 MB each, a compiler library's segments, for which `reserve_l3` failed: 539 MB of the 539 MB copied.

## Decision

1. **`reserve_l3` cuts new blocks while fewer tables are free than a mapping needs,** whatever the number already free. Cutting a block is its own function, `cut_l3_block`, which `take_l3` uses too.
2. **The limit of ADR 7mfs stands.** Past 64 table blocks, or when the pool runs out, `reserve_l3` fails, and the mapping is a copy, as before.
3. **A test on the hypervisor fails before the fix and passes after it.** `map_shift tables` takes 508 of the first block's 512 tables with one-page mappings, each in a slot of its own, then makes a shifted mapping that needs 7. It must show the file, and the free memory must fall by at most two blocks: a table block and the last slot's block, where a copy costs six. Before the fix it exits 5, the copy's check.

### Criteria

- The test above fails before the fix and passes after it.
- carboy's cold build makes no image copy of a file the image shows as Linux maps it: the bytes copied fall to those of the small files that do not start on a page.
- The lock's held and waited ticks fall, and the tree's footprint does not rise.
- carboy's cold build in a world is no slower than before (median). This is also a check of ADR k2q7's speed criterion against the host.

### Results

Measured with ledgerbook on the machine of [ADR k9k5](k9k5-a-move-between-address-spaces-copies-only-the-spans-in-use.md), the machine quieter than for ADR k9k5 (load average 3 to 6).

- **The test, met.** `a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block` exits 5 before the fix and passes after it. The other 9 tests of `map_shift` pass.
- **Copies, met.** `belljar-step-6v-profile`, batch `20261212T110001-b16f`, 5 interleaved runs of each counts build: 175,800 bytes copied from the image in 36 copies, against 615,730,812 in 42 (the 6 fixed copies are gone). Table blocks: 2 against 1.
- **The lock, met, with the spreads apart.** Held 7.68 M ticks (7.26–7.83 M) against 8.98 M (8.62–10.3 M), 14 % less. Waited 21.7 M (18.9–24.7 M) against 36.2 M (29.2–41.2 M), 40 % less.
- **Memory, met.** The tree's peak footprint: 850 MiB (765–933) against 1,029 MiB (900–1,082), 17 % less. The pool's peak: 494 blocks against 612.
- **The build, met.** `belljar-step-6v-gate`, batch `20261212T110043-d84e`, 10 interleaved runs each, all passed: 1,372 ms (1,330–1,507) in a world, against 1,554 ms (1,385–1,691) before, within the noise, and **1,770 ms (1,714–1,914) on the host, with the spreads apart**. ADR k9k5's build was already below the host with the spreads apart in this sitting. Neither run checks the two small projects of ADR k2q7's speed criterion. The end of this loop measures them.

### Not verified

- The limit of 64 table blocks itself, still not reached by any build measured (ADR 7mfs).
- Windows and Linux behaviour: as in [ADR k9k5](k9k5-a-move-between-address-spaces-copies-only-the-spans-in-use.md), not on Windows.

## Consequences

**Positive**

- A toolchain's large libraries are named, not copied, in every process, as ADR 7mfs decided. The build's copies from the image are now only of small files that do not start on a page.
- Less memory work under the lock, so less waiting for it.

**Negative**

- A mapping may now cut a table block where it made a copy before. A block of tables costs 2 MiB of the pool until the world ends, as ADR 7mfs says. It replaces a copy of the mapping, which costs more.

## Alternatives considered

- **Have `take_l3` cut a block on request.** A flag on `take_l3` would do the same with a less clear call. Rejected for the separate function.
- **Count the tables a mapping needs per block and fail early.** The count is already made, and the fix only makes its answer true. Rejected as more code for no gain.
