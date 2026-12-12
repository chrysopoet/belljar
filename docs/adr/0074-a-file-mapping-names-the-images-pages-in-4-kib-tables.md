---
number: 0074
title: "File mappings copied at each page's first write"
type: piece
status: Approved
date: 2026-12-12
amends: [0026, 0029, 0038]
needs: [0026, 0029, 0034, 0038, 0050, 0052]
---
# ADR 0074: File mappings copied at each page's first write

Approved by the owner's standing instruction of 2026-12-12 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) (deferred) planned 4 KiB tables for file mappings as the first step to a build faster than the host's. Its profile of carboy's cold build counted 674 copies of image files into the pool, 8.4 GB, 58 % of the time the sentry's lock was held. 588 of them are a loader's `MAP_FIXED` segments at an address the image's single mapping cannot show ([ADR 0026](0026-step-5a-mmap-of-an-image-file.md) maps a file's bytes only at the image's own address). ADR 0053's open question was whether to build it now, as a piece. This ADR answers yes and builds the first part.

The program's memory is named in 2 MiB blocks ([ADR 0029](0029-program-memory-backed-on-first-touch.md)). The host maps the image at the guest address `IMAGE_BASE`, which is also its physical address in the guest. A level 3 entry can name any 4 KiB page of it, at any virtual address. Hypervisor.framework maps memory in 16 KiB pages, but that is the second stage of translation. The guest's own tables use a 4 KiB granule, so a level 3 entry may name each 4 KiB page of the image.

## Decision

1. **A private mapping of an image file names the image's pages, wherever it is placed.** When `file_mmap` would copy a file's bytes from the image, it asks the memory to name them instead (`Memory::map_image`). This covers a fixed mapping at another address, and a mapping longer than the file's last page. ADR 0026's conditions on the file stay: it starts on a 4 KiB boundary in the image, and the rest of its last page is zero. Pages of the mapping past the file's last page are anonymous and zero, as now. A mapping that fits in the file and is not fixed is still the image's own address (ADR 0026), which costs no table. A shared writable mapping, a file the layer wrote, and a memory that cannot name pages (the default of `Memory::map_image`) are copies, as now.
2. **A 2 MiB slot is a block or a table,** as in [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md). A slot that holds a page of a file gets a level 3 table. The program's other pages in that slot come from one pool block, the slot's block, at their own offset in it. The slot's block is taken at the first touch of a page that is not a file's, and every page of the slot that names nothing then names the block's page. A slot that holds only file pages costs no block. A slot that was a block becomes a table whose entries name that block's pages, with no copy. Slots with no file page stay blocks, as now.
3. **A page of the block under a file page is zero.** The heap zeroes the pages it hands out (`Memory::zero`), and a file page is named only over pages just handed out. `zero` of a file page names the block's page under it, or nothing when the slot has no block. So unmapping a file page, or mapping something over it, never shows old bytes.
4. **A write to a file page copies that page.** File pages are read-only, with a software bit (`FILE`, bit 56) that says the page is the image's. The first write by the program or the sentry copies the 4 KiB page into the slot's block, at the same offset, and names it there, writable. The copy is made safe to run (`sync_code`). As in [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md), a loader's data segment costs only the pages it writes.
5. **Level 3 tables come from pool blocks.** A table block is a pool block cut into 512 tables, written through the physmap ([ADR 0034](0034-processes-vfork-wait4-and-an-address-space-each.md)). It is taken when no table is free, and recorded for the host's clear like any block. It is kept until the world ends: a compiler's libraries need about 130 tables, a quarter of one block. A table is given back when its slot is released whole, when a space is dropped, and at `execve`. A world has at most 64 table blocks (32,768 tables, the file pages of 64 GiB); past that, a mapping is a copy.
6. **`munmap` of whole slots, `madvise(DONTNEED)` and a space's end give back the slot's table and its block,** and remove the stale translations of every page of the slot on every vCPU. A part of a slot is cleared by `zero` (decision 3).
7. **`fork` copies a slot's table.** The child's table names the same image pages, which stay read-only. The pages of the slot's block are shared copy-on-write, through the block's share count, as [ADR 0038](0038-fork-copy-on-write-blocks.md) shares blocks. The first write to a page of the block by either side copies the whole block, as ADR 0038 does, and names the copy in the writer's table. A write to a file page that needs the block makes the block the writer's own first.
8. **The host reads program memory through level 3 entries, and from the image.** The host's walk of the tables (`layout::translate`) follows a level 3 table in the pool, and answers with a piece of the image for a file page or for the image's own range, read-only. A standard-stream `write` of a mapped file's page reads the image's bytes. The host never writes into the image: a piece of it is refused for a write.
9. **The host maps the image to the guest readable and runnable.** A loader runs a library's code from the pages it names, so the image is mapped `HV_MEMORY_READ | HV_MEMORY_EXEC`. It was mapped readable only: code at the image's own address (ADR 0026) could not run either, a defect no test had shown, since a loader's copies ran from the pool. The test `code_mapped_from_a_file_runs_where_it_is_named_and_at_the_images_address` fails without it.
10. **Stale translations are removed by page when there are few, and by address space otherwise.** Giving back or clearing up to 32 pages of a slot removes each page's translation (`tlbi vaae1is`). More than that removes the address space's translations at once (`tlbi aside1is`). Removing all 512 by page cost more than the copies saved: the first profile of the build (batch `20261212T093605-d085`) was no faster than main.
11. **`zero` over a table slot clears in two passes.** It clears every file page of the range first, removes their translations once, and then names the block's pages under them. A translation is removed once per call, not once per page.
12. **The host's walk answers page by page.** Adjacent pieces are not merged into one. Merging changed how the host grows what it reads into, and broke `tests/remap.rs`.
13. **No setting.** The granule is set as in [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md).

### Criteria

- **Copies:** in the profile of carboy's cold build, the copies from the image's bytes fall from 674 to fewer than 100, and the copied bytes from 8.4 GB to below 1 GB.
- **Speed:** carboy's cold build in a world is faster than with main (median, the spreads apart) in step-6d's gate, both builds signed once. The two small projects are not slower than with main.
- **RAM:** the tree's peak footprint of carboy's build falls from main's.
- **Reliability:** the gate's runs all end 0.
- **No cost where nothing is file-mapped:** the walk and `heap_loop` within their noise, before and after.
- **Tests:** a mapping at a shifted address shows the file's bytes and the zero tail and takes no pool block but its table block. A write copies one page, as in [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md). A partial `munmap` and a mapping over a file page read zero. `fork` with a file mapping, as in [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md). A `write` to standard output from a mapped page. The host's walk through a level 3 table. Core tests with the slice memory.

### Results

Measured on 2026-12-12 on an Apple M5 Pro with macOS 27.2, the machine not quiet (load average about 3). Median, then range, with ledgerbook.

- **Copies, met.** The profile of carboy's cold build (`belljar-step-6t-profile`, batch `20261212T094145-771a`, 5 runs each, a counting build of main and of the change) counted 41 copies from the image's bytes, 539 MB, against main's 674, 8.36 GB. 633 mappings named the image's pages instead, 7.8 GB, and 21,064 pages were copied at their first write. The world took one table block.

  | | main | this ADR |
  |---|---|---|
  | wall time | 2227 ms (2141–2604) | 1666 ms (1592–1765) |
  | lock held, ticks | 24.3 M | 13.1 M |
  | lock waited for, ticks | 93 M | 43.9 M |
  | pool peak, blocks | 1052 | 612 |
  | faults | 1912 | 22,977 |

- **Speed, met.** Step-6d's gate (`belljar-step-6t-gate`, batch `20261212T094231-f6b9`, 10 runs each, interleaved, both builds signed once):

  | project | host | main | this ADR |
  |---|---|---|---|
  | carboy | 1945 ms (1747–2167) | 2654 ms (2411–3237) | 1880 ms (1713–2149) |
  | prmerge | 920 ms (840–1131) | 810 ms (743–985) | 673 ms (630–875) |
  | fsworkload | 926 ms (799–1097) | 851 ms (702–1071) | 677 ms (583–822) |

  carboy is faster than with main, and the spreads do not overlap. Against the host, all three medians are lower, but the spreads overlap: within the noise.
- **RAM, met.** The tree's peak footprint of carboy's build: 976 MiB (767–1114), against main's 1417 MiB (1402–1996). Its peak memory: 2400 MiB (2257–2590) against 3766 MiB (2618–3846). The two small projects fall too: prmerge from 494 to 296 MiB, fsworkload from 646 to 448 MiB.
- **Reliability, met.** The gate's 90 runs all ended 0.
- **No cost where nothing is file-mapped, met within the noise.** The walk (`belljar-step-6t-walk`, 20 runs each, release): 571,269 ticks (559,347–600,410) against main's 549,499 (544,674–617,243), batch `20261212T094532-b791`. Again: 605,092 (560,506–702,410) against 589,699 (549,308–645,264), batch `20261212T094558-b211`. `heap_loop 50` (`belljar-step-6t-heap`, batch `20261212T094535-d80f`): 56.5 ms (47.0–63.7) against 55.4 ms (49.8–65.2). The spreads overlap in all three. The walk's median is 3 to 4 % higher in both of its batches, though.
- **Tests, met.** `crates/belljar-hvf/tests/map_shift.rs` runs the testkit's `map_shift` in a world, over a 12 MiB file and a file of code: `a_mapping_at_a_shifted_address_shows_the_file_and_costs_no_copy`, `a_write_copies_one_page_and_leaves_the_image_as_it_was`, `pages_unmapped_or_mapped_over_read_zero`, `after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages`, `the_host_writes_a_file_page_and_the_images_own_range_to_standard_output`, `threads_fault_on_the_same_slot_at_once`, `a_process_that_ends_gives_its_tables_and_blocks_back` and `code_mapped_from_a_file_runs_where_it_is_named_and_at_the_images_address`. The host's walk: `translation_follows_a_level_3_table_into_the_pool_and_the_image` in `layout.rs`. The core, with the slice memory: `a_private_mapping_away_from_the_image_names_the_images_pages` and `a_mapping_that_cannot_name_the_images_pages_is_a_copy` in `crates/belljar-linux/tests/filemap.rs`.

### Not verified

- **The walk's small rise.** Its median is 3 to 4 % higher in two batches, within the noise on a loaded machine. Whether it is a real cost of the checks for a table slot on the paths of anonymous memory is not known.
- **Faster than the host.** The build's medians are below the host's, but the spreads overlap. That is not shown.
- **The 64-block limit on tables** is not reached by any test or build. Past it a mapping is a copy, by the code, untested in a world.
- **potion's userland pack test** (`coreutils_and_bash_from_a_userland_pack_run`) was not run: the pack could not be installed here, as potion's store refuses a folder that ignores case. The other opt-in tests ran and passed: `real_dynamically_linked_programs_run`, `node_runs_what_a_harness_needs` and `a_file_past_the_first_gib_of_the_image_reads_whole`.
- **Linux and Windows.** The sentry runs only on Hypervisor.framework. `crosscheck` lints and tests the portable crates in a Linux container and under Wine. Windows behaviour is not verified.

## Consequences

- A toolchain's libraries cost a world tables, not copies.
- The sentry's memory code gains a second granule. Every path that names a block (backing, zeroing, give-back, fork, a space's end, the host's walk) learns a slot that is a table.
- Tables for the same library are made again in each process (ADR 0053, alternative 5).
- Anonymous memory in a slot that is a table is still taken a block at a time (ADR 0053, alternative 4).
- `madvise(DONTNEED)` on a private file mapping reads as zero after, as a copy did. Linux reads the file's bytes again.

## Alternatives considered

- **Copy each page of a file mapping at its first touch instead of naming the image.** It would remove the copies of pages never touched, but each touched page is still a copy and a fault. Rejected: the image's pages can be named for nothing.
- **Copy only the 4 KiB page at a write after a `fork`, not the whole slot block.** It saves memory after a `fork`, but it needs a block for each side and a count for each page. Rejected for now: ADR 0038's block copy is measured, and a `fork` followed by `execve`, the common case, writes few blocks.
- **Level 3 tables from the tables of the sentry's block.** It has 232 tables for every space's level 1 and 2 tables. A compiler alone needs about 130. Rejected (ADR 0053, decision 4).
- **Give a table block back to the pool once all its tables are free.** It saves at most a few blocks a world. Left for later: a table block is a small part of what a build uses.
