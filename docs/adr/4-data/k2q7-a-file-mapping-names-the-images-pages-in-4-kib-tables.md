+++
id = "k2q7"
title = "A file mapping names the image's pages"
date = 2026-12-11
needs = ["tu5k", "p3p8", "pae9", "naan", "x5cd", "798r"]
amends = ["tu5k", "p3p8", "naan"]
supersedes = []

[[claims]]
id = "c1"
text = "A file mapping at an address other than the image's own shows the file's bytes"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_at_a_shifted_address_shows_the_file_and_costs_no_copy"

[[claims]]
id = "c2"
text = "A private mapping away from the image's address names the image's pages and reads zero past the file's end"
check = "test crates/belljar-linux/tests/filemap.rs::a_private_mapping_away_from_the_image_names_the_images_pages"

[[claims]]
id = "c3"
text = "A shared mapping of an image file is a copy and does not name the image's pages"
check = "test crates/belljar-linux/tests/filemap.rs::a_mapping_that_cannot_name_the_images_pages_is_a_copy"

[[claims]]
id = "c4"
text = "A write to a mapped file page copies that page and leaves the image unchanged"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_write_copies_one_page_and_leaves_the_image_as_it_was"

[[claims]]
id = "c5"
text = "A process that ends gives back its tables and blocks"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_process_that_ends_gives_its_tables_and_blocks_back"

[[claims]]
id = "c6"
text = "A mapping that needs more tables than are free takes a new table block"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block"

[[claims]]
id = "c7"
text = "After a fork, each side sees only its own writes to a mapped file's pages"
check = "test crates/belljar-hvf/tests/map_shift.rs::after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages"

[[claims]]
id = "c8"
text = "The host writes a mapped file page to standard output with the file's bytes"
check = "test crates/belljar-hvf/tests/map_shift.rs::the_host_writes_a_file_page_and_the_images_own_range_to_standard_output"

[[claims]]
id = "c9"
text = "Pages unmapped or mapped over read as zero"
check = "test crates/belljar-hvf/tests/map_shift.rs::pages_unmapped_or_mapped_over_read_zero"
+++
# ADR k2q7: A file mapping names the image's pages

## Context

[ADR 798r](798r-a-file-the-layer-has-not-written-is-mapped-from-the-image.md) brought carboy's cold build in a world from 1938 ms to 1699 ms, against the host's 1465 ms, and its tree footprint from 1831 MiB to 1697 MiB, against the host's 321 MiB. The owner asked for the build to be faster than the host if that is possible, with the least RAM and disk.

**The Linux toolchain is faster than the host's on this machine.** The same cold build of carboy in Docker's Linux VM, with the image the world's root was copied from, takes 1379 ms with the container's start included, 10 % less than the host's 1537 ms in the same sitting (ledgerbook `belljar-step-6d-linux`, batch `20261211T090727-4576`, 10 runs each, interleaved, the spreads apart). A world starts in about 20 ms, so a world that ran the toolchain at its own speed would beat the host by more than Docker does.

**What the world adds** was counted on ADR 798r's build (ledgerbook `belljar-step-6d-profile`, medians of 5 cold builds):

| Under the sentry's lock | Share of the 18.1 M ticks held |
|---|---|
| Copies of image files into the pool: 674 copies, 8.4 GB | 10.6 M ticks, 58 % |
| Anonymous `mmap`: 11,780 calls | 1.9 M ticks, 10 % |
| Zeroing blocks used before: 2,980 blocks | 1.7 M ticks, 9 % |
| Faults (backing a block on first touch): 1,916 | 1.3 M ticks, 7 % |
| Everything else (some 98,000 calls) | about 2.6 M ticks, 15 % |

While the lock was held, other vCPUs spun waiting for it for 66 M ticks, 2.75 s of CPU. The pool's peak was 1,068 blocks, 2.1 GiB.

**The copies that remain are a loader's segments.** 588 of the 674 are `MAP_FIXED` mappings of a library's segments, at an address whose distance from the file's offset differs from that of the library's first mapping. `librustc_driver` is laid out by its linker with each segment 64 KiB further in memory than in the file. The image is mapped once, at one address, and the program sees a file's bytes there only at the file's own distance, so ADR tu5k's rule ("in the image's range only at the file's own address") makes each of those segments a copy. The cause is that the program's memory is named only in 2 MiB blocks ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)): no entry can name a 4 KiB page of the image at another address. [ADR naan](../3-interfaces/naan-fork-copy-on-write-blocks.md), decision 8, already named level 3 tables as the alternative to its 2 MiB granule.

## Decision

Built in part by [ADR 7mfs](7mfs-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) (decisions 1 to 8, with the changes it records there; 0074 is the record of what was built). The options for speed under Alternatives stay open, and the next ADR for the lock takes them over. Its status stays Proposed, as the format allows.

What was proposed, not built, at the time: The options and their order for a build faster than the host's are under Alternatives; this ADR takes the first.

1. **A file mapping of a file the layer has not written names the image's pages.** For each 4 KiB page of the mapping, a level 3 entry names the image's page at the file's offset, whatever the address the program or its loader asks for. A fixed mapping and a mapping placed by the sentry are the same. ADR tu5k's conditions on the file stay: it starts on a 4 KiB boundary (carboy's large files do) and the rest of its last page is zero (carboy's ADR 0014). Otherwise, and for a file the layer wrote, the mapping is a copy, as now.
2. **A 2 MiB slot of the program's memory is a block or a table.** A slot that holds a file page gets a level 3 table. The program's own pages in that slot come from one pool block, the slot's block, at the page's own offset in it. The slot's block is taken on the first such touch, as a block is now, so a slot that holds only file pages costs no block. A slot that was a block when a file mapping lands in it becomes a table whose entries name that block's pages, with no copy. Slots with no file pages stay 2 MiB blocks, as now.
3. **A write to a file page copies that page.** File pages are named read-only with the copy-on-write bit of ADR naan. The image's pages are read-only to the guest in any case. The first write by the program or the sentry copies the 4 KiB page into the slot's block, and points the entry there, writable. A loader's data segment and its relocations cost the pages they write, not the segment.
4. **Level 3 tables come from the pool.** The 112 tables of the sentry's block cannot hold them: a compiler maps its two large libraries, `librustc_driver` and `libLLVM` (110 MB and 164 MB as files), which needs about 130 tables per process, an estimate from their sizes. A table block, a pool block carved into 512 tables and reached through the physmap, is taken when the first is needed. Tables are given back when a slot is unmapped whole, when a space is dropped, and at `execve`.
5. **`munmap`, `madvise(DONTNEED)` and a mapping over a mapping clear the entries they cover,** invalidate those pages on every vCPU (`tlbi vae1is`), and give back the slot's table, and the slot's block, once nothing names them.
6. **`fork` copies a slot's table.** The child's table names the same image pages. Pages of the slot's block are shared copy-on-write through the slot's block, as ADR naan shares blocks, with the block's share count. A write copies the 4 KiB page into the writer's own slot block.
7. **The host reads program memory through level 3 entries.** A `write` to a standard stream from a mapped file's page reads the image's bytes. The host's walk of the tables accepts an entry into the image's range, read-only, besides the pool ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md), decision 8).
8. **No setting.** The granule is decided per slot, by what is mapped in it.

### Criteria, to be measured with ledgerbook before this ADR is approved

- **Speed:** carboy's cold build in a world is faster than on the host (median, spreads apart), in step-6d's gate with both builds signed once. The two small projects stay at or below the host.
- **RAM:** the tree's peak footprint of carboy's build falls by at least 40 % from ADR 798r's 1697 MiB.
- **Disk:** unchanged. A world writes only its layer, which a build's output fills and file mappings do not touch.
- **Reliability:** 100 cold builds of carboy in a row all end 0, as ADR x5cd's gate did.
- **No cost where nothing is file-mapped:** the walk gate and heap_loop within their noise, before and after.
- **Tests:** a mapping at a shifted address shows the file's bytes and the zero tail, with no pool block taken. A write copies one page and leaves the image unchanged. A partial `munmap` of a file mapping. `fork` with a file mapping, where each side sees only its own writes. `execve` gives the tables back. The host reads a mapped file's page for a `write`. Threads fault on the same slot at once. A hypervisor test for each, and the core tests with a fake memory.

### Not verified

Everything above: nothing is built. The share of time each option saves is estimated from the profile, not measured.

## Consequences

- A toolchain's libraries cost a world tables, not copies: about 520 KiB of tables for a compiler's libraries, an estimate, where it costs a copy of each segment that a loader places at a shifted address now.
- The sentry's memory code gains a second granule. Every path that names a block (backing, zeroing, give-back, fork, the host's walk) learns a slot that is a table. This is the largest change to the memory since ADR dpam, and it is tested as one.
- Tables for the same library are made again in each process. Sharing them, by placing a library at the same address in every space, is a later option (Alternatives).

## Alternatives considered

The options for a build faster than the host's, with the least RAM and disk, in the order recommended:

1. **Name the image's pages in 4 KiB tables (this ADR).** It removes 58 % of the time the lock is held, the largest single part, along with most of the pool's peak. Chosen.
2. **Hold the lock for less, after 1 is measured.** The calls that read no shared state (clocks, IDs, `getpid`) could go without it, and the lock could be split, say into memory, files and processes. Waiting threads could also stop spinning (`wfe`), which saves CPU rather than time. Each of these is its own ADR, once 1 shows what remains.
3. **Zero a block used before away from the lock,** or give it back to the host and take a fresh zero one, which also lowers the footprint. 9 % of the hold. After 1.
4. **4 KiB pages for anonymous memory in a slot that is a table.** A slot's block is taken whole now. Taking only the touched pages would lower the footprint further, at the cost of a fault for each page. After 1, if the footprint still matters.
5. **Share a library's tables across processes** by placing it at the same address in every space, as the sentry places a mapping that is not fixed. That saves the table writes and their memory for each compiler. After 1.
6. **Map the image a second time, 64 KiB further, so that a 2 MiB block can show a shifted segment.** It works only for segments whose shift is the same, needs one mapping of the image for each shift, and still needs a table where a segment ends inside a block. Rejected.
7. **A faster linker in the world** (`lld` instead of GNU `ld`). It changes the toolchain being measured, not belljar. The gate compares the toolchain as it comes. Rejected for the gate.
8. **Copy each library once and share the copy between processes.** It costs memory for bytes the image already holds, and needs a rule for when a copy goes stale. Rejected.
