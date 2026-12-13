+++
id = "zyq4"
title = "Speed, memory and image reads after spike 1"
date = 2026-12-09
needs = ["4bc4", "x397"]
amends = ["4bc4"]
supersedes = []

[[claims]]
id = "c1"
text = "A world that starts on a kept platform begins with clear registers, even after a world that filled them"
check = "test crates/belljar-hvf/tests/start.rs::a_world_after_one_that_filled_its_registers_starts_clear"

[[claims]]
id = "c2"
text = "Programs run in turn at the same addresses each run their own code"
check = "test crates/belljar-hvf/tests/start.rs::programs_in_turn_at_the_same_addresses_each_run_their_own_code"

[[claims]]
id = "c3"
text = "A second world on the same platform gives the same output and status"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_second_world_on_the_same_platform_runs_clean"

[[claims]]
id = "c4"
text = "A ring answer carries the same bytes as the ordinary call"
check = "test crates/belljar-hvf/tests/ring.rs::the_ring_carries_the_same_bytes_as_the_ordinary_call"

[[claims]]
id = "c5"
text = "The ring's host thread parks when idle, and calls still arrive after it has parked"
check = "test crates/belljar-hvf/tests/ring.rs::the_host_thread_parks_when_idle_and_the_calls_still_arrive"

[[claims]]
id = "c6"
text = "A request on the ring is claimed by exactly one answerer, even when answerers race"
check = "test crates/belljar-ring/src/lib.rs::concurrent_claims_give_each_request_to_one_answerer"

[[claims]]
id = "c7"
text = "The batch is remapped once it reaches the batch size"
check = "test crates/belljar-hvf/src/batch.rs::the_batch_is_remapped_once_it_reaches_the_batch_size"

[[claims]]
id = "c8"
text = "Writes below the batch size remap nothing"
check = "test crates/belljar-hvf/src/batch.rs::writes_below_the_batch_size_remap_nothing"

[[claims]]
id = "c9"
text = "A touched range is rounded out to whole host pages and kept inside the region"
check = "test crates/belljar-hvf/src/mac.rs::a_range_is_rounded_out_to_host_pages_and_kept_in_the_region"

[[claims]]
id = "c10"
text = "A freed block that is mapped again reads as zero"
check = "test crates/belljar-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claims]]
id = "c11"
text = "The warm reserve of a world is 64 MiB"
check = "test crates/belljar-hvf/tests/heap.rs::the_warm_reserve_of_a_world_is_64_mib"

[[claims]]
id = "c12"
text = "A file's inode number is its entry number in the image, with its type and size"
check = "test crates/belljar-linux/tests/answers.rs::fstat_and_newfstatat_give_the_type_size_and_entry_number"

[[claims]]
id = "c13"
text = "A read-only mapping of a large image file reads the file's bytes"
check = "test crates/belljar-linux/tests/filemap.rs::a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image"

[[claims]]
id = "c14"
text = "A mapping of an image file reads the same bytes as a read of it"
check = "test crates/belljar-hvf/tests/filemap.rs::mapping_and_reading_give_the_same_bytes"

[[claims]]
id = "c15"
text = "A write to a mapped image page leaves the image as it was"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_write_copies_one_page_and_leaves_the_image_as_it_was"

[[claims]]
id = "c16"
text = "After a fork, each side sees only its own writes to a mapped file's pages"
check = "test crates/belljar-hvf/tests/map_shift.rs::after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages"

[[claims]]
id = "c17"
text = "A damaged image is refused before any world runs on it"
check = "test crates/belljar-hvf/tests/hypervisor.rs::an_image_with_damaged_structure_is_refused_before_anything_runs"

[[claims]]
id = "c18"
text = "A lookup that finds nothing is recorded in the read set"
check = "test crates/belljar-linux/tests/answers.rs::a_missing_path_is_enoent_and_a_miss_is_recorded"

[[claims]]
id = "c19"
text = "A read set too small for its lookups says it is incomplete"
check = "test crates/belljar-linux/tests/answers.rs::a_read_set_keeps_what_was_read_and_says_so_when_it_is_too_small"

[[claims]]
id = "c20"
text = "A lookup relative to an open folder starts from that folder"
check = "test crates/belljar-linux/tests/answers.rs::relative_paths_start_at_the_descriptor_folder"

[[claims]]
id = "c21"
text = "A write past the layer's budget spills, and the written bytes read back unchanged"
check = "test crates/belljar-hvf/tests/layer.rs::a_write_past_the_budget_spills_and_the_spilled_pages_cost_no_memory"
+++
# ADR zyq4: Speed, memory and image reads after spike 1

Decisions 1 to 7 were approved by the owner on 2026-12-09. Decisions 8 to 16, on reading an image in a world, were added later the same day from carboy's ADR 0004 and a review of the two ADRs together. The owner chose to keep them in this ADR rather than a new one, which sets aside the rule that an approved ADR is not edited (general principle 0007), so the whole ADR was Proposed again; the owner approved it, with decisions 8 to 16, on 2026-12-09.

A second sitting of probes, the same evening, measured what the first left to step 4 or to an open question: the floor of a system call, a ring whose host thread parks, handing freed memory out again, the host's touch of guest pages, and decision 9's probe of files read or mapped ([The second sitting](#the-second-sitting)). It changes decisions 2, 4, 5 and 9, and the improvements recommended for implementation, with the step and the phase of the organisation's ADR 0003 that builds each, are in [What is implemented](#what-is-implemented).

A third sitting measured the open questions that a probe could answer: a pool of started processes, many worlds mapping one image, part of a file read or mapped, and the warm reserve ([The third sitting](#the-third-sitting)). It changes decisions 1, 3, 5 and 9, the improvements recommended for implementation, and the open questions. The owner chose to merge it into this ADR rather than keep it apart, so the ADR was Proposed again.

A fourth sitting, on 2026-12-10, traced real programs in a Linux container for the two questions left to a real program: whether a shim for fused calls is worth it, and how soon programs take back the memory they free ([The fourth sitting](#the-fourth-sitting)). It changes decisions 5 and 10. The owner's choices of 2026-12-10 on the other open questions (one VM for each world, a reserve of 64 MiB, the memory snapshot in carboy's file of extents) are in decisions 5 and 6. The owner approved the third and fourth sittings' changes on 2026-12-10.

## Context

### The gains at a glance

The gains are a world's start and its reset, a system call the sentry answers, a crossing to the host by a ring, an image mapped rather than copied, a clone charged for what it writes, and a pool of waiting processes. Each gain, its baseline and the figures are in [the evidence file](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), entry 2026-12-09, the gains at a glance, with the notes to each figure.

### What was left open

[ADR x397](../2-design/x397-spike-1-the-sentry-runs.md) found that a world with no guest kernel starts faster and holds less memory than a microVM. It left these unknown:

- what a world's start and memory are made of;
- what a crossing to the host costs, and how to make it cheaper;
- what a guest's memory costs on Hypervisor.framework: when it is charged, how it is given back, and how an image and a clone are best mapped.

A program of probes answered them, before the real crates of step 4 are written. It reuses spike 1's loader and page tables. It adds a sentry with more ways to reach the host, a guest driven by a control block, and host probes that do the same work with no VM. Every run is recorded with ledgerbook in belljar's workspace. Figures are medians, with the range in brackets. Memory is `phys_footprint`, the figure macOS charges, read with `task_info`, unless it says resident memory.

The program has tests (the local 5-minute group), so the figures do not rest on the probes alone. They check:

- that the footprint read agrees with the kernel's own;
- that the extra regions are mapped exactly where they should be;
- that the guest's clock agrees with the host's;
- that every probe ends with its own checks passed, such as an image's checksum, the host seeing the guest's writes, and a clone's source unchanged.

### What was measured

The measured figures of this section are in [docs/evidence/0003-speed-memory-and-image-reads-after-spike-1.md](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), the entry of 2026-12-09, with their batch ids.

### What carboy's measurements add

The figures of carboy's measurements, and the sums built on them, are in [the evidence file](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), with the entry of 2026-12-09. They show that, with a stored path index, the calls a guest makes are most of a read's time, and that the image should hold the index.

### What a review of this ADR and carboy's ADR 0004 found

- **carboy's format reader has no stated home in the guest.** The sentry looks paths up in carboy's index, inside the guest, at the kernel's privilege and with no heap. Unless carboy's reading code runs there, belljar writes a second reader of carboy's format, and the format's logic is in two products.
- **When a read-set bit is set was belljar's choice,** "on open", in the first text of decision 8. What counts as a read (an open, a read, a `stat`, a lookup that finds nothing) decides whether a reuse or a refresh is sound, so it is carboy's.
- **A lookup that finds nothing was in no read set.** A build checks many paths that do not exist (compiler include paths, cargo's lookups). If a later run reuses a result while one of those paths has appeared, the result is wrong.
- **Entry numbers are the inode numbers a program sees.** git keeps each file's inode number in its index. If a refreshed image numbers its entries differently, git sees every file as changed and hashes them all again.
- **Toolchains look files up relative to a folder** (`openat` with a folder's descriptor). carboy's index hashes full paths, so the sentry would join the folder's path and the name in a buffer for each call.
- **A memory snapshot is not a layer.** Decision 6 keeps a world's memory in a file, and carboy's ADR 0004 makes a layer a file of 16 KiB extents that can be mapped privately. Both are page-aligned extents mapped privately into a clone, and neither ADR said who owns the format of a memory snapshot.
- **A spill makes the second charge.** A layer is written in guest memory and spilled to a file by carboy. The spill makes the host read guest pages, which decision 4 says brings a second charge.
- **A cold read costs several times a warm one.** carboy measured both for `ws-100000`.
- **A layer is written in the guest, but carboy's guest crate only read.** Copy-up, whiteouts and the layer's index would have been written by the sentry in carboy's format, and the spill had no stated protocol between carboy, which decides when, and belljar, which owns the memory. carboy's ADR 0004 now puts the layer's writer in the same crate (its decision 9).
- **Symlinks and `..` were left to each reader.** carboy's ADR 0004 now resolves a path within one image (its decision 13); a target outside the image is belljar's, which may hold several.
- **The misses in a read set had no memory and no overflow rule.** The crate allocates nothing, and a build makes thousands of misses.
- **The page alignment of large files is decided in carboy's step 1, before belljar's step 4** measured whether mapping them pays.
- **The program's last read set had no keeper,** for the read-ahead of decision 16.

### The second sitting

The figures are in [the evidence file](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), entry 2026-12-09, the second sitting. They decided the cost of a call and of the sentry's code, how a parked host thread is woken, zeroing against replacing freed memory, the second charge and its remap, and the mapping of files against reading them.

### The third sitting

The figures are in [the evidence file](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), entry 2026-12-09, the third sitting. They decided that a pool of started processes is kept ahead, that worlds share an image without a copy each, that mapping part of a file gains nothing, and the warm reserve's rate.

### The fourth sitting

The figures are in [the evidence file](../../evidence/0003-speed-memory-and-image-reads-after-spike-1.md), entry 2026-12-09, the fourth sitting. Four real workloads, traced in a container, decided that fused calls are not offered, and that a freed block above the reserve is given back after it has stayed free for 250 ms.

## Decision

Decisions 1 to 16 were approved for implementation, with the second sitting's changes to 2, 4, 5 and 9. The third sitting's changes to 1, 3, 5 and 9, the fourth sitting's to 5 and 10, and the owner's choices in 5 and 6 were approved on 2026-12-10. The alternatives named under each are rejected unless it says otherwise.

### What is implemented

These improvements are recommended for implementation, each in the step of [ADR 4bc4](../1-product/4bc4-belljar-product.md) that builds its part, and in the phase of the organisation's ADR 0003 (the ideal sandbox as products) that holds that step:

- **Phase 2, the foundations:** belljar's steps 2 and 3, and carboy's steps 1 to 5, which give the image and the `no_std` crate that belljar links.
- **Phase 3, a program runs:** belljar's steps 4 to 6. Every improvement on the guest's path is built here.
- **Phase 5, swarms and the default:** belljar's steps 7 and 8, the clone and the pool.
- **Phase 6, the other systems:** these decisions are for the Hypervisor.framework adapter. The KVM and WHP adapters measure their own memory and crossings there, and keep what holds.

| Improvement | Decisions | Step | Phase | Measured gain |
|---|---|---|---|---|
| A world is a reset of a kept VM | 1 | 4 | 3 | 1.2 µs against 72 µs for a new VM, 60× |
| Crossings through a ring, whose host thread spins 5 µs, then parks; a parked call answered on the vCPU's thread, which wakes the thread only in a burst | 2 | 4 | 3 | In a burst 183 ns against spike 1's 729 ns, 4.0× (150 to 190 ns in the second sitting); between bursts 0% of a core, at 0.76 to 2.1 µs a call |
| An image mapped from its file, privately, never copied, and shared by every world that maps it | 3 | 4 | 3 | 2.4× over a first pass; 0.45 MiB of footprint against 128.5 MiB; 0.47 MiB a world however many map it, against 128.5 MiB a world for a copy |
| A program loaded by mapping its file; every range the host touched remapped onto itself, in batches | 4 | 4 | 3 | 64 MiB less for each 64 MiB the host touches, in 136 µs |
| Freed memory kept warm up to a reserve of 64 MiB, and given back above it in 2 MiB blocks with `MADV_FREE_REUSABLE` after 250 ms free; all of it given back when the world is idle or ends; the sentry zeroes a page it hands out | 5 | 4 | 3 | a 64 MiB loop: 0.33 ms kept warm against 4.02 ms given back each time; 58 µs per MiB reused against 1 MiB held; a build faults in again 1.9% of its time |
| The sentry's allocator fills whole 16 KiB pages and reuses warm memory | 7 | 4 | 3 | avoids 1.2 µs a page of first touch |
| A file call answered from the image's tables, allocating nothing | 8 | 4 | 3 | the whole read of `ws-100000` estimated at 18.3 ms, against the host's 2,106 ms |
| carboy's `no_std` crate reads the image and writes the layer in the sentry | 11 | 4 (reading), 5 (writing) | 3; carboy's crate in 2 | one reader of carboy's format |
| A spilled range of a layer mapped back as clean file pages | 15 | 4 | 3 | to be measured in step 4 (decision 15) |
| A guest's `mmap` of an image file points at the image's pages | 9 | 5 | 3 | footprint: under 1 MiB against the file's size for a copy; 0.57 to 0.71 of a read's time warm, for a whole file or a part |
| carboy decides what a read is; every access reported, misses included | 12 | 5 | 3 | a reuse that relied on a missing path is checked |
| `openat` relative to a folder, resolved by carboy | 13 | 5 | 3 | no copy of a path for each call |
| The same inode number across a refresh | 14 | 5 | 3 | `git status` hashes one file, not 100,000 (step 5) |
| A pool of processes started ahead, each with its VM made and waiting; a world runs in a waiting process | 1 | 7 | 5 | 5.8 µs a world against 6.0 ms in a new process, about 1,000×; about 2 MiB of footprint a process |
| A clone maps a memory snapshot, kept in carboy's file of extents, privately | 6 | 7 | 5 | 0.35 ms against 4.3 ms; charged 16.45 MiB against 80.5 MiB |
| A pooled world starts with its last read set in the page cache | 16 | 7 | 5 | built if step 7 shows a gain of 5 ms or more |

### Not implemented now

| Improvement | Why not now | When to take it up |
|---|---|---|
| A host thread for the ring that waits with `wfe` on the ring's cache line, not spinning | Not measured; it saves power, not a core, since the thread stays scheduled | If an idle world's spinning shows in a measurement of power |

### Not recommended

- **Replacing a freed block with fresh memory.** 4.91 ms per 64 MiB against 4.09 for `MADV_FREE_REUSABLE` and zeroing (second sitting). Decision 5's fallback is dropped.
- **Giving memory back as soon as a block is free.** Using it again costs about 1 µs a page, 14 times the zeroing of a warm page.
- **A parked host thread woken by the vCPU's thread for every call.** 5 to 9 µs a call, or 1.3 to 3.3 µs when the `hvc` also answers, and up to 56% of a core spent spinning after each wake (second sitting).
- **A host thread that always spins.** A whole core for each world, however rarely it calls.
- **A spin time of 50 µs or more.** It saves a guest that calls every 5 to 50 µs between 11% and 1% of its time, for a whole core.
- **A faster dispatch in the sentry as a gain of its own.** The sentry's code is 1.3 ns of a 31.3 ns call. Decision 8 still dispatches a file call first, because it costs nothing.
- **Accepting the second charge for pages the guest touched first.** Any touch of the host makes it, and the remap removes it in 136 µs per 64 MiB.
- **A private copy of an image for each world.** It charges each world twice the image's size: eight worlds with a 64 MiB image cost 1,028 MiB, against 3.75 MiB mapped (third sitting).
- **A guest-side shim for fused calls** (decision 10). It saves under 1% of the time of `git status`, `rg` and a build, and ties a program to belljar; only a program that does nothing but read small files gains about half (fourth sitting).
- **Several worlds in one VM.** The hardware would no longer separate worlds, and a pool costs only about 2 MiB of footprint a world (third sitting). The owner closed the question on 2026-12-10: one VM for each world.
- **A guest's `mmap` of an image file as a speed gain.** Mapping does not halve a read's time for a whole file or for any part of one (third sitting); decision 9 rests on the footprint alone.

### The decisions

1. **A world is a reset of a kept VM.** The Hypervisor.framework adapter keeps its VM and vCPU after a world ends. The next world loads its memory and resets the vCPU: 1.2 µs, against 72 µs for a new VM in a process that has one, and 719 µs for the first VM of a process. Hypervisor.framework allows one VM per process, so worlds that run at the same time need a process each. A pool of processes started ahead gives them, each with its VM made and waiting, built in step 7. The pool removes the process's start of 4.7 ms (linked with the framework) from each world, which is most of a world's start (see the start in [What was measured](#what-was-measured)). Measured in the third sitting: a world in a waiting process takes 5.8 µs, the round trip over a pipe included, and the first world in a process 34 µs. A process costs about 2 MiB of footprint, and needs no clone to be started.
2. **Crossings to the host go through a ring.** The sentry writes the call into a ring in shared memory, and a host thread polls it and answers: 183 ns, against 729 ns for spike 1's `hvc`.
   - The host thread spins for 5 µs with no request, then parks, so an idle world costs no core ([ADR 4bc4](../1-product/4bc4-belljar-product.md)).
   - A guest that finds it parked makes an `hvc`. The vCPU's thread answers that call itself, and wakes the host thread only when the previous such `hvc` came within the spin time, so a burst of calls goes back to the ring and a lone call costs no wake (second sitting: 0.76 to 2.1 µs a call, and 0% of a core, against 1.3 to 9 µs when every call wakes the thread).
   - The 5 µs was chosen on a guest that waits a fixed time between calls. Step 4 checks it on a real program; it is a constant of the adapter, not a setting.
   - `hvc` stays for a call that must wait, and for a fault.
3. **An image is mapped from its file, privately, and never copied.** A carboy image is mapped with `mmap` (`MAP_PRIVATE`), and the guest gets it read-only through its page tables and the hypervisor's mapping.
   - A load and a first pass over 64 MiB take about 4.8 ms, against about 11.4 ms for a copy: 2.4×.
   - Reading it costs 0.45 MiB of footprint, against 128.5 MiB.
   - Its pages are shared, through the page cache, by every world that maps it. Eight worlds that map one 64 MiB image are charged 0.47 MiB each, as one is, against 128.5 MiB each for a copy (third sitting).
   - A shared mapping is refused by the hypervisor, so it is not an option.
4. **The host does not touch a page of guest memory before the guest has.**
   - belljar loads a program by mapping its file, as for an image.
   - A boundary call that makes the host read or write guest pages, such as a `write` to a host port, makes the second charge, even on pages the guest touched first: a read of 64 MiB by the host took the footprint from 64 to 128 MiB (second sitting). The adapter therefore remaps the ranges such calls touched onto themselves, in batches, as ampoule ADR 0071 does: 136 µs per 64 MiB brings the footprint back to 64 MiB, and the guest does not fault on those pages again.
5. **Freed memory leaves the VM in 2 MiB blocks, when it stays free.** The sentry gathers freed pages. When a whole 2 MiB block is free, the adapter unmaps it from the VM, marks it `MADV_FREE_REUSABLE`, and maps it again: 253 µs per 64 MiB, to a footprint of 0.
   - The contents may remain until the system takes the pages, so the sentry zeroes a page with `dc zva` when it hands it out again, as Linux requires of fresh memory. Measured in the second sitting: a freed 64 MiB handed out again costs 4.09 ms this way, against 4.91 ms for a block replaced with fresh memory, so the block is never replaced.
   - **A freed block stays warm until it has stayed free.** A page given back costs about 1 µs when it is used again, 14 times the 72 ns of zeroing a warm page. So the sentry keeps freed blocks for its own allocations, and gives back the blocks a world does not reuse: those above a warm reserve, and all of them when the world is idle or ends.
   - **The reserve's rate is measured** (third sitting, on a program that frees and allocates 64 MiB in a loop): each MiB given back costs 58 µs each time it is used again, and each MiB kept costs 1 MiB of footprint, in a straight line with no knee. Step 4's bar of at most 1 ms per 64 MiB loop needs a reserve of about 52 MiB of the 64. **The owner chose a reserve of 64 MiB for each world** on 2026-12-10, so that loop runs warm (0.33 ms), and all of it is given back when the world is idle or ends.
   - **A block above the reserve is given back after it has stayed free for 250 ms** (fourth sitting). Real programs take memory back within 3 ms inside a process, and a build takes it back across its processes after 94 ms at the median and 244 ms at p90, measured under `strace`, which slows it 5.6 times, so 250 ms covers nearly all of it untraced. With the 64 MiB reserve, what a build still faults in again costs about 1.9% of its time. Step 4 checks the hold time on the same build in a world.
6. **A clone maps a snapshot of the world's memory from a file, privately** (step 7). It takes 0.35 ms per 64 MiB, against 4.3 ms for a full copy, and is charged exactly the pages it writes (16.45 MiB, against 80.5). Its writes run at full speed after the first. **carboy keeps the snapshot in its file of extents, with a digest; belljar owns what is in it** (the owner, 2026-12-10). carboy stores and names the bytes as it does a layer's, and knows nothing of a VM: the registers, the memory map and the meaning of each range are belljar's.
7. **The sentry's allocator fills whole 16 KiB host pages, and a kept VM keeps its warm memory.** A first touch costs about 1.2 µs per host page whatever is done before it, so a world that touches 1 GiB of new memory pays about 77 ms. Reusing warm memory is the only way around it.
8. **The sentry answers a file call on an image from the image's tables, and allocates nothing for it.**
   - A file descriptor is a slot in a table of fixed size, holding an entry number and an offset.
   - A path is read in place from the guest's memory, and found in carboy's stored path index.
   - `getdents` returns entry numbers as the inode numbers. They are the image's, as [ADR 4bc4](../1-product/4bc4-belljar-product.md) says, and stay the same across a refresh (decision 14).
   - The read set is a bitmap in the world's own memory, with a bit for each entry. carboy defines its type, and when a bit is set (decision 12).
   - A file call is dispatched before the checks the probes' sentry makes for other calls (about 3 ns, note 2).
9. **A guest's `mmap` of a file of an image points the guest's page tables at the image's pages,** read-only or private, with no copy. It is built in step 5, where `mmap` is added.
   - **The probe ran, and the speed criterion is not met.** On 1,000 files of 1 MiB read whole, the mapping took 0.86 of the read's time on the first pass and 0.58 warm, against a bar of at most half (second sitting). Reading only part of each file, 16 KiB to 256 KiB, does not change it: 0.81 to 0.92 on the first pass and 0.57 to 0.71 warm (third sitting).
   - **It is recommended for memory instead, and the owner decides.** A guest's `mmap` of an image file is either the image's pages, charged nothing (0.91 MiB for 1000 MiB of files), or a copy in the world's memory, charged in full. Programs map large files (`rustc` its libraries, `git` its packs), so a copy charges a world their size, against expectation 3 of the organisation's ADR 0003. The criterion becomes: a guest's `mmap` of 1000 MiB of image files adds under 2 MiB of footprint, and its warm read takes no longer than the copy's.
   - **Files of 16 KiB or more must start on a page boundary in carboy's image,** for this mapping to need no copy. carboy's step 1 decides it (carboy's ADR 0004, open questions); belljar asks for it.
10. **No fused call is offered to a guest.** No guest-side shim makes `open`, `read` and `close` one call, and no `getdents` returns bytes. It ties a program to belljar, and saves under 1% of the time of `git status` (0.4%), `rg` (0.6%) and a build (0.01%); only a program that does nothing but read small files saves about half (fourth sitting).
11. **The sentry uses carboy's own code to read an image and write a layer, with no copy of either format in belljar.** carboy's core crate is `no_std`, with no allocation and no call to the host (carboy's ADR 0004, decision 9). The sentry links it, and holds no code that knows carboy's formats.
   - It gives the crate the memory for a layer's pages and for a read set's buffer of misses, from the world's memory.
   - carboy decides when a range is spilled, and names it; the adapter has `carboy-fs` write it on the host, then maps it back (decision 15).
   - The adapter has `carboy-fs` check an image once, on the host, before mapping it into a guest. The crate never panics, so a fault in an image is an error the sentry turns into `EIO`, never a stop of the sentry.
12. **carboy decides what a read is; belljar reports every access.** The sentry calls carboy's read set for each open, read, `stat` and lookup, and carboy sets the bits it defines. Among those it records a lookup that finds nothing, with the path's hash, so a reuse that relied on a path's absence can be checked (carboy's ADR 0004, decision 10). belljar sizes the buffer for those misses, and reports a read set marked incomplete as it is, in a world's result; it never reports it as complete.
13. **A lookup relative to a folder hashes only the name, and carboy resolves it.** carboy's path hash can continue from a saved state (carboy's ADR 0004, decision 11). A folder's descriptor slot holds its entry number and the hash state of its path, and `openat` hands both and the name to carboy, which follows `.`, `..` and symlinks within the image (carboy's ADR 0004, decision 13). The sentry decides only what carboy leaves to it: a symlink whose target leaves the image, which it resolves against the world's other zones, and the Linux error for each outcome (`ENOENT`, `ELOOP`, `ENOTDIR`).
14. **A program sees the same inode number for an unchanged file after a refresh.** carboy keeps an unchanged path's entry number across a refresh of an image (carboy's ADR 0004, decision 12), and the sentry gives it as the inode number. Measured in step 5: after a refresh that changed one file of `ws-100000`, `git status` hashes one file, not 100,000.
15. **A spilled range of a layer becomes clean file pages.** After carboy spills a range of a layer to its file, the adapter takes that range out of the VM and maps the spilled file there privately (decisions 5 and 3). The data written stays readable, and costs no footprint of its own and no second charge. Measured in step 4, with the probes' two halves (freeing 64 MiB in 253 µs; a file mapping, 0.45 MiB of footprint): it is built if a spilled 64 MiB range costs under 1 MiB of footprint after it, and is read back at the speed of a mapped image.
16. **A world from a pool starts with the image's read set in the page cache.** Before a pooled world runs a program, the adapter asks the host to read ahead the parts of the image in a read set its caller gives, such as that program's last one, through the file, not a mapping, so nothing is charged twice. carboy turns the read set into byte ranges (carboy's ADR 0004, decision 10). belljar keeps no read set between runs: a world returns its read set, and the caller keeps it. Measured in step 7: it is built if the first cold read of `ws-100000` falls from about 19.6 ms toward the warm 3.8 ms.

The format of a world's memory snapshot (decision 6) is belljar's. If carboy offers a file of page-aligned extents with a digest, a memory snapshot is kept in it, so a clone maps its memory and its layer the same way. carboy's ADR 0004 holds that as an open question.

### What this adds to the plan of ADR 4bc4

| Step | Phase | Added to "done when" |
|---|---|---|
| Before carboy's step 1 | 2 | Done: the probe of decision 9 is recorded (second sitting, batch `20261209T175449-227d`) |
| 4, static programs over an image | 3 | The image is mapped from its file, and the guest's read of a 64 MiB image adds under 1 MiB of footprint. Eight worlds reading one image add under 1 MiB each for it. A crossing through the ring has a median under 300 ns, in a burst. A call to a parked host thread, answered on the vCPU's thread, has a median under 2.5 µs, and a world that calls less often than the spin time costs its host thread under 1% of a core. A freed 2 MiB block brings the footprint back down within 1 MiB. A page handed out again after a free reads as zero. A program that frees and allocates 64 MiB in a loop pays no more than 1 ms per loop for it, so its blocks stay warm. After a boundary call that touched 64 MiB of guest pages, and its remap, the footprint is within 1 MiB of what it was. An idle world's host thread is parked. The table of gains above is measured again on the real crates. The whole read of `ws-100000` in a world has a median of at most 20 ms (18.3 ms estimated), and so at most 50 ns for each call. The read of `ws-1m` is within 1.25 times the host's. A read of `ws-1m` by `read` and by a mapping is recorded. The sentry links carboy's core crate, reads the image and writes the layer with it, and holds no code of its own for either format. A damaged image is refused on the host before it is mapped. A spilled range is mapped back, and reads the same bytes. A spilled 64 MiB range costs under 1 MiB of footprint (decision 15) |
| 5, `git` and `cargo build` | 3 | A guest's `mmap` of an image file copies nothing: mapping 1000 MiB of image files adds under 2 MiB of footprint, and a warm read of them takes no longer than with `read` (decision 9). `openat` relative to a folder makes no copy of the path (decision 13). After a refresh that changed one file, `git status` hashes one file (decision 14). A lookup that found nothing is in the read set, and a full buffer of misses gives a read set marked incomplete (decision 12). A symlink to another zone is followed, and one that loops gives `ELOOP` (decision 13) |
| 7, clone | 5 | A clone of 64 MiB is made in under 1 ms, and is charged within 1 MiB of what it writes. A pool of kept processes gives a world in under 10 µs, and a waiting process costs under 3 MiB of footprint. A pooled world's first cold read of `ws-100000` is recorded with and without the read-ahead (decision 16) |

## Consequences

**Positive**
- Starting a world is near 1 µs in a kept process, and 5.8 µs through a pool of waiting processes, so a world for each tool call is cheap.
- A crossing to the host costs a quarter of spike 1's, without an exit (a round trip with a polling thread, note 3).
- An image costs a world no memory of its own, as on the host, and every world shares its pages: eight worlds pay 0.47 MiB each for one image.
- Memory a guest frees goes back to the system, as on the host. ADR 4bc4 claimed it, and this shows how.
- A clone is charged only what it writes.

- The read of the 100,000 small files in a world is estimated at 18 ms, against the host's 2,106 ms, with no guest shim. The sentry's fast path is small: a table of slots, a hash lookup and a copy.
- A guest's `mmap` of an image file costs no copy and no footprint, and its warm read equals the host's mapped read (decision 9).
- The read set costs no shared memory and no write to an image.
- carboy's format is read by one piece of code, in the guest and on the host alike.
- A reuse that rests on a path's absence is checked, not assumed.
- git and other tools that keep inode numbers do not redo their work after a refresh.
- Written data that has been spilled stops costing a world memory.

- A boundary call no longer leaves a world charged twice, for pages the guest touched first or not, for 136 µs per 64 MiB.
- A world that frees and allocates again keeps its memory warm, and a world that frees for good gives it back.
- An idle world's host thread is parked, and a world that calls rarely pays an `hvc`, not a spinning core.

**Negative**
- A host thread for each world's ring, and a spin time to tune.
- A pool of processes, and the work of keeping it.
- The sentry zeroes pages that it hands out again.
- The adapter keeps track of which ranges the host touched, and remaps them.
- The guest stays slower than the host at what the hypervisor does for each page: a first touch (1.7×), and a first read of an image page (2.1× per page, 1.8× over the image). A crossing to the host also stays 2.2× slower than a host system call.
- The figures come from probes, not from belljar's crates. Step 4 measures them again in the real code.

- The whole-read estimate is arithmetic from two sets of probes, and step 4 may not find 18 ms.
- A guest's `mmap` of an image file needs page-table work in the sentry. carboy's files of 16 KiB or more must start on a page boundary for it (carboy's open question, its step 1).
- A program that reads a great many small files stays at about 31 ns a call, 30 of them the hardware's `svc` and `eret` (second sitting), which no format changes.
- belljar depends on a carboy crate built for a guest: `no_std`, no allocation, and a hash with a state that can be saved. It gives that crate the memory for a layer's pages and a read set's misses, and follows its protocol for a spill.
- A world's result carries its read set, which may be marked incomplete, and the caller keeps it.
- The read set grows by the lookups that find nothing, which a build makes by the thousand.
- Keeping entry numbers across a refresh constrains carboy's pack.

- Decision 9 is recommended against its own speed criterion, which failed; it rests on the footprint instead, and the owner decides.
- A world holds a warm reserve of 64 MiB while it runs, and gives back a block above it after 250 ms free. A build then faults in again about 1.9% of its time (fourth sitting).
- A pool holds about 2 MiB of footprint for each waiting process.
- A call to a parked host thread costs about an `hvc`, several times a call through a spinning ring.
- The ring's spin time was chosen on a guest that waits a fixed time between calls, not on a real program; step 4 checks it on one.

## Alternatives considered

- **For 1, one process and one VM for each world.** Simpler, but each world pays a process (4.7 ms, linked with the framework) and its first VM (719 µs). Rejected.
- **For 1, a pool built only with clone.** Not needed: processes started ahead give a world in 5.8 µs (third sitting). Clone stays for snapshots (decision 6).
- **For 3, reading the sharing of an image's pages from the system's free pages.** Rejected as a measure: a gigabyte of private copies did not move the count, so it cannot show sharing (third sitting).
- **For 2, an `hvc` for every crossing.** No host thread, but four times the cost. Rejected.
- **For 2, the arguments of an `hvc` in a mailbox in memory.** No gain over reading the registers (786 against 819 ns). Rejected.
- **For 2, a host thread that always spins.** The fastest at every gap, but a whole core for each world. Rejected.
- **For 2, a parked thread woken for every call,** with or without the `hvc` answering the call. 1.3 to 9 µs a call, and the thread spins again after each one. Rejected.
- **For 2, a spin time of 50 µs or more.** Saves a guest that calls every 5 to 50 µs between 11% and 1% of its time, for a whole core. Rejected.
- **For 3, copying the image into guest memory,** as spike 1 does. 2.4 times slower over a first pass, and charged twice its size. Rejected.
- **For 4, accepting the second charge.** Simpler, but a world that writes a great deal through the boundary is charged up to twice its memory. Rejected.
- **For 5, `madvise` on memory the VM maps.** It gives nothing back. Rejected.
- **For 5, replacing every freed block with fresh memory.** Zero at once, but 4.91 ms per 64 MiB handed out again, against 4.09 ms for `MADV_FREE_REUSABLE` and zeroing (second sitting). Rejected; no longer the fallback.
- **For 5, giving a block back as soon as it is free.** Simplest, but a block used again costs about 1 µs a page, 14 times the zeroing of a warm one. Rejected.
- **For 6, `mach_vm_remap` with copy.** Faster to make, but the guest's writes keep faulting and are not seen in the footprint. Rejected.
- **For 6, a full copy.** It costs the whole memory for each clone. Rejected.
- **For 7, touching or locking guest memory from the host before the guest uses it.** It saves about 10% of a first touch, and makes the second charge. Rejected.
- **Moving `x0` out of the way before an `hvc`,** in case the framework took SMCCC-like calls. Not needed on this macOS. A test keeps checking it on each new macOS.
- **Several worlds in one VM,** each in its own address space, so that one process holds many worlds. The sentry would then be the only boundary between worlds, not the hardware. Rejected, and closed by the owner on 2026-12-10.
- **Waiting for the real crates before measuring.** The decisions above shape the crates of step 4, so they come first.

- **For 8, building the path index when an image is opened.** No change to carboy's format, but a world pays 18.8 ms at 1,000,000 entries and 8 MiB of memory. Rejected by carboy's ADR 0004.
- **For 9, reading large files through `read` only, and a guest's `mmap` of an image file as a copy.** Simple, and the mapping did not halve the read's time (second sitting). Rejected because the copy charges a world the mapped file's size; the owner may choose it.
- **For 10, a guest-side shim for fused calls.** Saves about 10 ms of 18, but only for a program that loads it. Rejected: under 1% of a real program's time (fourth sitting), and belljar runs unmodified programs ([ADR 4bc4](../1-product/4bc4-belljar-product.md)).
- **For 11, a reader of carboy's format written in belljar.** No `no_std` constraint on carboy, but the format would be read by two pieces of code in two products. Rejected.
- **For 12, setting a bit on open only.** Simpler, but a reuse after a path appears is wrong. Rejected.
- **For 11, writing the layer in belljar's sentry, with carboy only reading.** carboy's crate stays smaller, but belljar would hold carboy's layer format. Rejected.
- **For 13, the sentry follows symlinks and `..` itself.** No resolution in carboy, but each reader of an image would hold its own rules for links. Rejected.
- **For 16, belljar keeps each program's last read set.** Nothing for the caller to keep, but belljar would keep data between runs. Rejected.
- **For 13, joining the folder's path and the name in a buffer of the slot.** Simple, but a copy for each call, and a limit on a path's length in the slot. Rejected, unless step 5 finds the hash's state too large for a slot.
- **For 14, an inode number derived from the path's hash.** Stable without carboy's help, but two paths can share it, which a program cannot tell from a hard link. Rejected.
- **For 15, keeping a spilled range in guest memory.** Simpler, but the world pays twice for it after the spill. Rejected, if step 4 shows decision 15 works.
- **For 16, no read-ahead.** Nothing to build, and every pooled world's first cold read pays the disk. Kept if step 7 shows the gain under 5 ms.
