+++
id = "chrysopoet/belljar/tu5k"
area = "data"
needs = ["chrysopoet/belljar/zyq4", "chrysopoet/belljar/x397", "chrysopoet/belljar/2qux", "chrysopoet/belljar/jup3", "chrysopoet/belljar/rncn", "chrysopoet/belljar/as6z", "chrysopoet/belljar/dpam"]

[[claim]]
id = "c1"
text = "A read-only mapping of an image file gives the file's bytes at their address in the image, with the rest of the last page zero, and the file is in the read set"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claim]]
id = "c2"
text = "munmap, read-only mprotect and madvise on an image mapping succeed, and a writable mprotect of it is ENOSYS"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claim]]
id = "c3"
text = "A writable mapping, a mapping past the file's last page, and a small file's mapping are copies in memory"
check = "test crates/belljar-linux/tests/filemap.rs::a_mapping_that_cannot_be_the_image_is_a_copy"

[[claim]]
id = "c4"
text = "A mapping of a file whose last page is not zero is a copy whose tail reads as zero"
check = "test crates/belljar-linux/tests/filemap.rs::a_large_file_whose_last_page_is_not_zero_is_a_copy"

[[claim]]
id = "c5"
text = "Each refused file mapping answers its own errno"
check = "test crates/belljar-linux/tests/filemap.rs::what_a_file_mapping_refuses_has_its_own_errno"

[[claim]]
id = "c6"
text = "A mapping of a file the layer has not written is the image's address after the layer has changed other files, and a mapping of a written file is a copy"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claim]]
id = "c7"
text = "Random memory calls give an arena address or an errno and never panic"
check = "test crates/belljar-linux/tests/properties.rs::random_memory_calls_give_arena_addresses_or_errnos_and_never_panic"

[[claim]]
id = "c8"
text = "Mapping a tree and reading it give the same bytes and sum"
check = "test crates/belljar-hvf/tests/filemap.rs::mapping_and_reading_give_the_same_bytes"

[[claim]]
id = "c9"
text = "A file mapping at an address other than the image's own shows the file's bytes"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_at_a_shifted_address_shows_the_file_and_costs_no_copy"

[[claim]]
id = "c10"
text = "A private mapping away from the image's address names the image's pages and reads zero past the file's end"
check = "test crates/belljar-linux/tests/filemap.rs::a_private_mapping_away_from_the_image_names_the_images_pages"

[[claim]]
id = "c11"
text = "A small file's mapping, and a mapping of a file whose last page is not zero, are copies and name no image pages"
check = "test crates/belljar-linux/tests/filemap.rs::a_mapping_that_cannot_name_the_images_pages_is_a_copy"

[[claim]]
id = "c12"
text = "A write to a mapped file page copies that page and leaves the image unchanged"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_write_copies_one_page_and_leaves_the_image_as_it_was"

[[claim]]
id = "c13"
text = "A process that ends gives back its tables and blocks"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_process_that_ends_gives_its_tables_and_blocks_back"

[[claim]]
id = "c14"
text = "A mapping that needs more tables than are free takes a new table block"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block"

[[claim]]
id = "c15"
text = "After a fork, each side sees only its own writes to a mapped file's pages"
check = "test crates/belljar-hvf/tests/map_shift.rs::after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages"

[[claim]]
id = "c16"
text = "The host writes a mapped file page to standard output with the file's bytes"
check = "test crates/belljar-hvf/tests/map_shift.rs::the_host_writes_a_file_page_and_the_images_own_range_to_standard_output"

[[claim]]
id = "c17"
text = "Pages unmapped or mapped over read as zero"
check = "test crates/belljar-hvf/tests/map_shift.rs::pages_unmapped_or_mapped_over_read_zero"

[[claim]]
id = "c18"
text = "A private mapping of an image file is the image's own pages at any address, with zeros past the file's last page"
check = "test crates/belljar-linux/tests/filemap.rs::a_private_mapping_away_from_the_image_names_the_images_pages"

[[claim]]
id = "c19"
text = "A shared writable mapping of a file opened to read alone is EACCES"
check = "test crates/belljar-linux/tests/filemap.rs::a_mapping_that_cannot_name_the_images_pages_is_a_copy"

[[claim]]
id = "c20"
text = "Code mapped from an image file runs from the image with no copy, and a fixed mapping of bytes the image already holds keeps its address"
check = "test crates/belljar-linux/tests/filemap.rs::a_loaders_fixed_and_runnable_mappings"

[[claim]]
id = "c21"
text = "A read-only mapping of a large image file is its bytes in the image, with no copy"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claim]]
id = "c22"
text = "A file the layer has written is mapped as a copy that shows its bytes"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_after_a_change_is_a_copy_through_the_layer"

[[claim]]
id = "c23"
text = "A file the layer has not written stays an image mapping after a change elsewhere"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claim]]
id = "c24"
text = "A fixed read-only mapping at a shifted address shows the file's bytes, zeros after its end, and costs no copy"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_at_a_shifted_address_shows_the_file_and_costs_no_copy"

[[claim]]
id = "c25"
text = "A write to a page of a writable file mapping copies that page, and the image keeps its bytes"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_write_copies_one_page_and_leaves_the_image_as_it_was"

[[claim]]
id = "c26"
text = "A page that is unmapped or mapped over reads zero, and the pages beside it still show the file"
check = "test crates/belljar-hvf/tests/map_shift.rs::pages_unmapped_or_mapped_over_read_zero"

[[claim]]
id = "c27"
text = "After a fork each side sees only its own writes to the file's pages"
check = "test crates/belljar-hvf/tests/map_shift.rs::after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages"

[[claim]]
id = "c28"
text = "A standard-output write of a file page gives the file's bytes as the host reads them from the image"
check = "test crates/belljar-hvf/tests/map_shift.rs::the_host_writes_a_file_page_and_the_images_own_range_to_standard_output"

[[claim]]
id = "c29"
text = "Code mapped from a file runs both at a shifted address and at the image's own address"
check = "test crates/belljar-hvf/tests/map_shift.rs::code_mapped_from_a_file_runs_where_it_is_named_and_at_the_images_address"

[[claim]]
id = "c30"
text = "Threads that read a fresh file mapping at once each see the file's bytes and keep their own write"
check = "test crates/belljar-hvf/tests/map_shift.rs::threads_fault_on_the_same_slot_at_once"

[[claim]]
id = "c31"
text = "A process that ends gives its tables and blocks back, so the next one's memory comes out the same"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_process_that_ends_gives_its_tables_and_blocks_back"

[[claim]]
id = "c32"
text = "A mapping that needs more tables than are free takes a new table block and shows the file"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block"

[[claim]]
id = "c33"
text = "The host's walk of program memory follows a level 3 table and answers a file page with the image's own bytes"
check = "test crates/belljar-hvf/src/layout.rs::translation_follows_a_level_3_table_into_the_pool_and_the_image"

[[claim]]
id = "c34"
text = "The host reads a block that a fork shares, and never writes it"
check = "test crates/belljar-hvf/src/layout.rs::a_block_a_fork_shares_is_read_but_never_written_by_the_host"

[[claim]]
id = "c35"
text = "A mapping that needs more table entries than are free takes a new table block and shows the file without a copy"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block"

[[claim]]
id = "c36"
text = "After the layer has changed, a read-only mapping of a file the layer has not written is at the image's address, for a descriptor opened before the change and for one opened after"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claim]]
id = "c37"
text = "Once the layer holds a write to a file, a mapping of that file is a copy that shows the write"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claim]]
id = "c38"
text = "A mapping of a file the layer holds bytes of is a copy that shows those bytes"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_after_a_change_is_a_copy_through_the_layer"

[[claim]]
id = "c39"
text = "A shared writable mapping's writes are in the file after munmap, up to the file's size, and a larger mapping made again shows them"
check = "test crates/belljar-linux/tests/layer.rs::a_shared_writable_mapping_is_written_back_at_munmap"

[[claim]]
id = "c40"
text = "msync writes back and keeps the mapping, a closed descriptor keeps it, and msync with no mapping answers for the memory alone"
check = "test crates/belljar-linux/tests/layer.rs::msync_writes_back_and_a_closed_descriptor_keeps_the_mapping"

[[claim]]
id = "c41"
text = "A part of a shared mapping unmapped is written back and leaves, the rest stays shared, a cut in the middle leaves two, and a file opened to read alone has none"
check = "test crates/belljar-linux/tests/layer.rs::a_part_unmapped_is_written_back_and_the_rest_stays_shared"

[[claim]]
id = "c42"
text = "A write-back past the layer's budget asks for a spill and changes no entry, and munmap made again writes every byte"
check = "test crates/belljar-linux/tests/layer.rs::a_write_back_past_the_budget_spills_and_munmap_is_made_again"

[[claim]]
id = "c43"
text = "In a world with a layer and a second thread, a shared writable mapping over written memory shows the file, and a write through it is in the file after munmap"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_copy_mapped_over_written_memory_shows_the_file_with_threads"

[[claim]]
id = "c44"
text = "fallocate of an open descriptor is EOPNOTSUPP and of a closed one EBADF"
check = "test crates/belljar-linux/tests/answers.rs::the_process_is_one_process_of_uid_0_with_fixed_limits_and_name"
+++
# A file mapping names the image's pages and copies a page at its first write

## Context

- A guest's `mmap` of an image file must not copy the file. `git` maps its packs and its index, and `rustc` and `cargo` map libraries of hundreds of MiB. A copy would charge a world the size of every file it maps. The decision rests on the footprint, not on speed: mapping does not halve a read's time.
- The image is mapped at `0x1_0000_0000` in the world, read-only, and the program can read all of it at EL0 ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)). A mapping that points into it exposes nothing new.
- carboy starts a file of 16 KiB or more on a 16 KiB boundary, and the rest of the file's last 4 KiB page is zero, so such a file can be mapped with no copy; carboy decides that, and belljar asks for it. Images made before that rule do not have the zeros.
- The program's memory is named in 2 MiB blocks ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). The guest's own tables use a 4 KiB granule, so a level 3 entry can name any 4 KiB page of the image at any virtual address. Hypervisor.framework's 16 KiB page is the second stage and does not limit this.
- Go's linker writes its output through a `MAP_SHARED` writable mapping of the file, after `fallocate` (which it skips on `EOPNOTSUPP`) and `ftruncate`. It maps the file again, larger, after `munmap`, and expects the bytes it wrote before to be in the file. A failed `mmap` ends the link (checked 2026-12-14, Go 1.27.4's `cmd/link`).
- A dynamic loader places a library's segments with `MAP_FIXED` at a distance from the file's offset that differs between segments. The image's single mapping can show a file's bytes only at the file's own distance, so a block-sized granule makes each such segment a copy. Copies made under the sentry's lock hold up every other vCPU.

## Current State

### A read-only mapping is the file's address in the image

- `mmap` of a file descriptor, `MAP_PRIVATE` or `MAP_SHARED`, with `PROT_READ`, gives the address of the file's bytes in the image plus the offset. Nothing is allocated and nothing is copied. The read set records the file as read.
- It holds when all of these are true:
  - the file starts on a 4 KiB boundary in the image;
  - the offset is a multiple of 4 KiB, else `EINVAL`, as on Linux;
  - the mapping ends within the file's last 4 KiB page, and the rest of that page is zero (the sentry checks it by reading it);
  - the world is sealed, or its layer has not written the file.
- A file the layer has not written is mapped this way whatever else the layer holds. When the layer has changes, `file_mmap` asks carboy's `LayerView::find_image_bytes` for the descriptor's path. If the answer is the image's bytes, the mapping is decided as for a sealed world. A file the layer holds bytes of is a copy through the layer.
- The answer is asked at each mapping and not kept on the descriptor. A descriptor opened before a change and one opened after both get it, and a write to the file between two mappings is seen by the next.
- `munmap`, `mprotect` to `PROT_READ` and `madvise` on the image's range answer 0 and change nothing. `mprotect` with `PROT_WRITE` there is `ENOSYS`.
- The memory port says where the image is: `Memory` gives the guest address of bytes in the image and the image's range, so the decisions stay in `belljar-linux`. The default answers none, so a memory that does not say gives copies.

### What is a copy

- A mapping that cannot be the image's address and cannot name the image's pages is a copy: a small file, a file of an older image whose last page is not zero, a file the layer wrote, a shared writable mapping, a mapping with `PROT_WRITE` of the image's own address. The sentry takes anonymous pages from the arena and copies the file's bytes into them. The rest reads as zero.
- A copy is writable even when only `PROT_READ` was asked. A write changes only the program's own copy, as `MAP_PRIVATE` would after its copy on write, where Linux would fault. This is a documented platform difference.
- What stays refused, each with its own errno: a shared writable mapping of a file opened to read alone (`EACCES`, as on Linux; every file of a sealed world is), `PROT_EXEC` or `MAP_FIXED` that no rule below allows (`ENOSYS`), a folder (`ENODEV`), a descriptor that is not open (`EBADF`), a length of 0 (`EINVAL`).

### A shared writable mapping is written back to the file

- A shared writable mapping of a file of the layer is a copy, as above, that the sentry records in a table of 16 (`belljar-linux/src/shared.rs`): its address space, its range, the file's offset and the description it maps, which it holds open, so the descriptor may be closed. A 17th is `ENOMEM`, and the copy is unmapped.
- **Its bytes reach the file when the mapping is written back:** at `munmap` of any part of it, at a fixed mapping over it, at `msync`, and before the process's memory goes at `execve` or at the end of the last process in its address space. Only the bytes up to the file's size are written, as Linux keeps none past it.
- **The write-back comes before the call, and is made again with it.** A write-back that asks for a spill changes no entry, and the call goes to the host as a spill and is made again, so the same bytes are written. The part of a mapping that `munmap` takes leaves the table; a cut in the middle leaves two entries.
- **`msync` writes back and keeps the mapping.** With no shared mapping it is 0 for mapped memory, `ENOMEM` for memory nothing maps and `EINVAL` for an address not on a page.
- `mremap` of a shared writable mapping is `ENOSYS`: the mapping's entry would not follow it.
- **Not carried, and said so:** a read of the file through `read` while the mapping lives shows the file as it was at the last write-back, where Linux shows the mapping's bytes at once. A `fork`'s child has the mapping as its own copy, not shared with the parent, and its writes reach no file. A process ended by a signal, or a world ended with its first process, does not write back.
- `fallocate` of an open descriptor is `EOPNOTSUPP`, as on a file system that has none: Go's linker goes on without it. A closed one is `EBADF`.

### A private mapping names the image's pages wherever it is placed

- When `file_mmap` would copy a file's bytes from the image, it asks the memory to name them instead (`Memory::map_image`). This covers a fixed mapping at another address, and a mapping longer than the file's last page. The file conditions above stay. Pages past the file's last page are anonymous and zero.
- A mapping that fits in the file and is not fixed is still the image's own address and costs no table.
- A shared writable mapping, a file the layer wrote, and a memory that cannot name pages (the default of `Memory::map_image`) are copies; a shared writable one is written back (above).

### A 2 MiB slot is a block or a table

- A slot that holds a page of a file gets a level 3 table. The program's other pages in that slot come from one pool block, the slot's block, at their own offset in it. The block is taken at the first touch of a page that is not a file's, and every page of the slot that names nothing then names the block's page. A slot that holds only file pages costs no block. A slot that was a block becomes a table whose entries name that block's pages, with no copy. Slots with no file page stay blocks. There is no setting: the granule is set per slot, by what is mapped in it.
- A page of the block under a file page is zero. The heap zeroes the pages it hands out (`Memory::zero`), and a file page is named only over pages just handed out. `zero` of a file page names the block's page under it, or nothing when the slot has no block. So unmapping a file page, or mapping something over it, never shows old bytes. `zero` over a table slot clears every file page of the range first, removes their translations once, then names the block's pages.
- Level 3 tables come from pool blocks. A table block is a pool block cut into 512 tables, written through the physmap, taken when no table is free, and recorded for the host's clear like any block. It is kept until the world ends. A world has at most 64 table blocks (32,768 tables, the file pages of 64 GiB). Past that, or when the pool runs out, a mapping is a copy.
- A table is given back when its slot is released whole, when a space is dropped, and at `execve`.
- `reserve_l3` cuts new table blocks while fewer tables are free than a mapping needs, whatever the number already free. Cutting a block is its own function, `cut_l3_block`, which `take_l3` uses too. A mapping that needs more tables than are free takes a new table block and shows the file.

### A write copies one page

- File pages are read-only, with a software bit (`FILE`, bit 56) that says the page is the image's. The first write by the program or the sentry copies the 4 KiB page into the slot's block, at the same offset, and names it there, writable. The copy is made safe to run (`sync_code`). A loader's data segment costs only the pages it writes. The image keeps its bytes.
- `munmap` of whole slots, `madvise(DONTNEED)` and a space's end give back the slot's table and its block, and remove the stale translations of every page of the slot on every vCPU. A part of a slot is cleared by `zero`.
- Stale translations are removed by page when there are few, and by address space otherwise: up to 32 pages a slot is `tlbi vaae1is` for each page, more than that is `tlbi aside1is` for the space.
- `fork` copies a slot's table. The child's table names the same image pages, which stay read-only. The pages of the slot's block are shared copy-on-write through the block's share count, as [ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md) shares blocks. The first write to a page of the block by either side copies the whole block and names the copy in the writer's table. A write to a file page that needs the block makes the block the writer's own first.

### The host and the image

- The host's walk of the tables (`layout::translate`) follows a level 3 table in the pool and answers with a piece of the image for a file page or for the image's own range, read-only. It answers page by page: adjacent pieces are not merged. A standard-stream `write` of a mapped file's page reads the image's bytes. The host never writes into the image: a piece of it is refused for a write. The host reads a block that a fork shares and never writes it.
- The host maps the image to the guest readable and runnable (`HV_MEMORY_READ | HV_MEMORY_EXEC`). A loader runs a library's code from the pages it names, and code at the image's own address must run too.

### Bounds

- The gate for mapping 1000 MiB of image files is in [ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)'s table.
- In carboy's cold build, copies from the image's bytes are fewer than 100, below 1 GB, and none is of a file that the image shows as Linux maps it. What is copied is the small files that do not start on a page.
- Nothing is slower where nothing is file-mapped: the walk and `heap_loop` stay within their noise.

## Consequences

- `git`'s packs and a toolchain's libraries cost a world tables, not copies, and are read at least as fast as by `read`. A build's compilers map their libraries from the image whenever the layer has not written those libraries.
- A small file's mapping is a copy, writable even when it was asked read-only. A program that writes to it changes only its own pages. On Linux it would fault.
- The program can already read the whole image, so a mapping exposes nothing new. The read set records the file a mapping names.
- The sentry's memory code has two granules. Every path that names a block (backing, zeroing, give-back, fork, a space's end, the host's walk) knows a slot that is a table.
- A table block costs 2 MiB of the pool until the world ends. It replaces a copy of the mapping, which costs more.
- Tables for the same library are made again in each process.
- Go's linker writes its output in a world. Each write-back of a mapping copies its bytes into the layer, the whole mapping and not only the pages written: a 2.5 MiB program is written once at each `munmap`.
- `madvise(DONTNEED)` on a private file mapping reads as zero after, as a copy did. Linux reads the file's bytes again.
- Behaviour on Linux and Windows is not verified: the sentry runs only on Hypervisor.framework. The limit of 64 table blocks is not reached by any test or build.

## Alternatives considered

- **Read large files through `read` only, and make a guest's `mmap` a copy.** Simple, but a copy charges a world the mapped file's size. Rejected.
- **Page tables of 4 KiB pages for every mapping at an address the program chooses.** It charges a world 2 MiB of tables per 1000 MiB mapped, the whole footprint budget. Rejected for tables only in the slots that hold a file page.
- **Refuse a read-only mapping that has to be a copy.** `git` maps small files read-only, so the refusal would stop it. Rejected; the difference is documented.
- **Map the image a second time, 64 KiB further, so a 2 MiB block can show a shifted segment.** It works only for segments with the same shift, needs one mapping per shift, and still needs a table where a segment ends inside a block. Rejected.
- **A faster linker in the world** (`lld` for GNU `ld`). It changes the toolchain being measured, not belljar. Rejected.
- **Copy each library once and share the copy between processes.** It costs memory for bytes the image already holds and needs a rule for when a copy goes stale. Rejected.
- **A shared writable mapping as a private copy, never written back.** Simple, but Go's linker wrote a program of zeros with no error. Replaced on 2026-12-14.
- **Write back only the pages the program wrote.** Less copied, but the sentry would need a dirty bit for each page of a copy. Rejected for now: a whole write-back costs a 2.5 MiB copy per link.
- **Name the layer's pages in the mapping, so its writes are the file's.** No write-back, and reads through `read` see the writes, but the layer's pages are not mapped into the program's memory, and a spill moves them. Rejected.
- **Keep the layer answer on the descriptor, worked out at open.** A write after the open would have to clear it on every descriptor of the file. Rejected.
- **Copy each page of a file mapping at its first touch instead of naming the image.** Each touched page would still be a copy and a fault. Rejected.
- **Copy only the 4 KiB page at a write after a `fork`, not the whole slot block.** It needs a block for each side and a count for each page. Rejected: a `fork` followed by `execve`, the common case, writes few blocks.
- **Level 3 tables from the sentry's own block.** It has 232 tables for every space's level 1 and 2 tables, and a compiler alone needs about 130. Rejected.
- **Have `take_l3` cut a block on request by a flag.** A separate function is clearer. Rejected.
- **Count the tables a mapping needs per block and fail early.** More code for no gain. Rejected.
