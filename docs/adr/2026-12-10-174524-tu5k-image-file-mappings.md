# ADR chrysopoet/belljar/tu5k: A file mapping names the image's pages and copies a page at its first write

## Context

- A guest's `mmap` of an image file must not copy the file. `git` maps its packs and its index, and `rustc` and `cargo` map libraries of hundreds of MiB. A copy would charge a world the size of every file it maps. The decision rests on the footprint, not on speed: mapping does not halve a read's time.
- The image is mapped at `0x1_0000_0000` in the world, read-only, and the program can read all of it at EL0 ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)). A mapping that points into it exposes nothing new.
- carboy starts a file of 16 KiB or more on a 16 KiB boundary, and the rest of the file's last 4 KiB page is zero, so such a file can be mapped with no copy; carboy decides that, and belljar asks for it. Images made before that rule do not have the zeros.
- The program's memory is named in 2 MiB blocks ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). The guest's own tables use a 4 KiB granule, so a level 3 entry can name any 4 KiB page of the image at any virtual address. Hypervisor.framework's 16 KiB page is the second stage and does not limit this.
- Go's linker writes its output through a `MAP_SHARED` writable mapping of the file, after `fallocate` (which it skips on `EOPNOTSUPP`) and `ftruncate`. It maps the file again, larger, after `munmap`, and expects the bytes it wrote before to be in the file. A failed `mmap` ends the link (checked 2026-12-14, Go 1.27.4's `cmd/link`).
- A dynamic loader places a library's segments with `MAP_FIXED` at a distance from the file's offset that differs between segments. The image's single mapping can show a file's bytes only at the file's own distance, so a block-sized granule makes each such segment a copy. Copies made under the sentry's lock hold up every other vCPU.

## Decision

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
