+++
id = "chrysopoet/belljar/bc8e"
area = "design"
needs = ["chrysopoet/belljar/jup3"]

[[claim]]
id = "c1"
text = "The last small set and first large set both erase program bytes throughout their blocks."
check = "test crates/belljar-hvf/src/mac.rs::clearing_eight_or_nine_dirty_blocks_leaves_no_program_bytes"

[[claim]]
id = "c2"
text = "Clearing held pages leaves fresh pages untouched and erases every written byte."
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_held_pages_and_faults_in_no_other"
+++
# Choose how to clear the pool by the size of the dirty set

## Context

The smallest program touches little of each 2 MiB block. Filling a whole block
can bring untouched pages into memory. A compiler often uses the whole block.
Checking its pages first costs a system call. The host already has the dirty
set when it clears a kept region.

## Current State

With at most eight dirty pool blocks, clear the pages that `mincore` marks
resident or paged out in every anonymous dirty block. With more than eight,
check only sparse blocks and fill the remaining dirty blocks with zeroes.
Keep the handling of snapshot mappings, errors and block return unchanged.
The count selects a clearing method. Every dirty block must still read as zero.

## Consequences

On Apple silicon, Ledgerbook batch `20261227T201420-b402` compared ten runs
per policy over 100,000 files, each with 101 starts. The median of the run
medians fell from 389208 to 299958 ns (p = 0.000011). First starts took about
5.3 ms either way. All 40 offline Carboy builds in `20261227T201423-ef54`
passed. Median wall time changed from 1766.029 to 1752.950 ms (p = 0.947).
The build comparison cannot rule out small regressions.

Eight blocks bound the extra residency checks to 16 MiB. The two workloads
support this setting on one machine. They do not establish an optimum for
other access patterns. See the [reproduction steps](../../crates/belljar-hvf/measurements/worlds/README.md).
