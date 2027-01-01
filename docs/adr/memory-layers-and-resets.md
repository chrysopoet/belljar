+++
id = "chrysopoet/vm/memory-layers-and-resets"
area = "data"
needs = ["chrysopoet/vm/process-vm-architecture"]

[[claim]]
id = "c1"
text = "Fresh guest memory mappings read as zero even when reusing previously written blocks"
check = "test crates/poet-vm-linux/src/heap/tests.rs::a_new_mapping_is_zero_even_over_old_bytes"

[[claim]]
id = "c2"
text = "Pool blocks returned to the host read as zero when mapped again"
check = "test crates/poet-vm-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claim]]
id = "c3"
text = "Outcome::peak_memory accurately tracks the highest count of simultaneously held 2 MiB pool blocks"
check = "test crates/poet-vm-hvf/tests/heap.rs::a_world_reports_the_most_memory_it_held_at_once"

[[claim]]
id = "c4"
text = "A second world on a kept platform runs clean with no state carried over"
check = "test crates/poet-vm-hvf/tests/hypervisor.rs::a_second_world_on_the_same_platform_runs_clean"

[[claim]]
id = "c5"
text = "Adaptive dirty-set clearing erases all program bytes across both small and large dirty sets"
check = "test crates/poet-vm-hvf/src/mac/tests.rs::clearing_eight_or_nine_dirty_blocks_leaves_no_program_bytes"

[[claim]]
id = "c6"
text = "The copy-on-write layer zone is mapped EL1-only and never accessible or executable from EL0"
check = "test crates/poet-vm-hvf/src/layout.rs::the_layer_is_the_sentrys_alone"

[[claim]]
id = "c7"
text = "Layer file writes, creation, truncation, and append follow Linux semantics and read back cleanly"
check = "test crates/poet-vm-linux/tests/layer.rs::a_new_file_is_written_and_read_back"

[[claim]]
id = "c8"
text = "Read-only file mappings point directly at the sealed image pages without copying"
check = "test crates/poet-vm-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claim]]
id = "c9"
text = "An image with a base and shared images maps as one read-only tree in guest memory"
check = "test crates/poet-vm-hvf/tests/base.rs::a_world_sees_one_tree_from_an_image_and_its_base"
+++

# Guest Memory Pool, Copy-on-Write Layers, File Mappings, and Kept-Platform Resets

## Current State

- **2 MiB guest memory pool with give-back and peak reporting:**
  - The sentry block (2 MiB at `0x4000_0000`) holds sentry code, page tables, control/result blocks, and stack. The guest pool consists of 2 MiB blocks starting at `0x8_0000_0000`, demand-backed on first touch up to host memory (max 32 GiB) or the caller's `World::memory` ceiling.
  - Freed 2 MiB blocks are returned to the host (`madvise`) so host memory falls after spikes, and re-zeroed before reuse.
  - `Outcome::peak_memory` reports the maximum simultaneously held pool blocks (in use or kept warm) in bytes.
- **Kept platform and adaptive dirty-set clearing:**
  - `HvfPlatform` retains its VM and vCPU across sequential worlds to eliminate VM creation latency. Between worlds, dirty pool blocks are cleared so nothing leaks across runs.
  - With at most 8 dirty pool blocks, the cleaner inspects residency via `mincore` and zeroes only resident/paged-out pages; with more than 8 dirty blocks, it uses `mincore` only for sparse blocks and bulk-zeroes dense dirty blocks.
  - Unchanged images verified once are not re-hashed on subsequent runs, while in-place modifications or renames trigger re-verification.
- **Sealed images, bases, shared images, and zero-copy file mappings:**
  - A world maps its primary image, optional `World::base`, and ordered `World::shared` images contiguously read-only from the host's page cache.
  - Aligned read-only `mmap` of an image file resolves directly to the image's guest physical pages with zero allocation or copying; writable private mappings copy-on-write on first write, and `MAP_SHARED` file mappings align span tracking and flushing to 4 KiB pages.
- **Copy-on-write layer zone:**
  - A writable world (`World::layer` or `World::resume_layer`) receives an EL1-only, non-executable (`PXN`/`UXN`) layer zone at `0x5_0000_0000` (up to 8 GiB, spilling to disk past the in-memory budget). Worlds without a layer are sealed read-only.
  - `World::read_only` marks specific absolute subtrees `EROFS` even when the world has a writable layer.
  - Compact layer sizing and guest allocator settings are kept explicit so build workloads balance throughput against whole-process peak RAM.

## Rationale & Trade-offs

- **Whole 2 MiB pool blocks:** Aligns with ARM64 level-2 block descriptors, minimizes stage-1 page table churn, and makes host memory return cheap, at the cost of 2 MiB accounting granularity for `World::memory` and `peak_memory`.
- **Direct image page mapping:** Mapping sealed images read-only lets large toolchains and 100,000-file trees be read at near-host speed without duplicating bytes across concurrent worlds.
- **Adaptive dirty-set clearing:** Calling `mincore` on every block was slower than bulk zeroing when many blocks were densely dirty, whereas `mincore` avoids faulting untouched pages in small/sparse runs. Switching at 8 dirty blocks gets the best of both regimes without relaxing isolation.

## Verification

- Memory pool, give-back, and peak reporting: `cargo test -p poet-vm-linux --lib heap && cargo test -p poet-vm-hvf --test heap`
- Kept-platform isolation and dirty-set clearing: `cargo test -p poet-vm-hvf --test hypervisor && cargo test -p poet-vm-hvf --lib mac::`
- Layer semantics, file mappings, and base/shared images: `cargo test -p poet-vm-linux --test layer --test filemap && cargo test -p poet-vm-hvf --test base`
