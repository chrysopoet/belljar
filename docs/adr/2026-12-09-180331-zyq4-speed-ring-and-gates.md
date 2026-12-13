# ADR zyq4: Speed: the ring, the kept VM and the measured gates

## Context

- belljar must be faster and smaller than a microVM and near the host on what a build does ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A world with no guest kernel starts fast and holds little memory, so what is left is the cost of a start, of a crossing to the host, of guest memory on Hypervisor.framework, and of reading an image.
- Hypervisor.framework allows one VM per process. A first touch of a host page costs the same whatever is done before it. A page the host reads or writes in guest memory is charged a second time to the process. A shared mapping is refused by the hypervisor.
- A world's read of an image is dominated by the system calls of the guest: a call is a trap into the sentry and the sentry's answer. A crossing to the host is rare by comparison.
- The sentry reads and writes carboy's formats through carboy's `no_std` crate, which allocates nothing and never calls the host. carboy decides what a read is, how a path is hashed and resolved, and when a layer spills.
- The program that runs in a world can write all of its own memory, but not the sentry's block.
- Speed claims are only as good as the terms they are measured on. Every gate below has a bound; the measured figures are in results.

## Decision

### The kept VM and the pool

1. **A world is a reset of a kept VM.** The Hypervisor.framework adapter keeps its VM and vCPU after a world ends. The next world loads its memory and resets the vCPU. A world that starts after another begins with every register clear.
2. **A pool of processes started ahead gives worlds that run at the same time,** each with its VM made and waiting, and a world runs in a waiting process. The pool removes the process start from each world. It is built with the clone, in step 7. The pool is the owner's choice of one VM for each world.
3. **The start gate is the kept region released after each world** (the variant of [ADR jup3](2026-12-10-105750-jup3-kept-region-and-image.md)). A world's start on the critical path, on a kept VM, with the image checked once and its file kept open, has a median of 71 us. The clear is off the critical path, except when the next world starts before the previous clear has ended: that world waits for the clear, so no world sees another's memory.
4. **A clone maps a snapshot of the world's memory from a file, privately** (step 7). It is charged exactly the pages it writes. carboy keeps the snapshot in its file of extents, with a digest; belljar owns what is in it. carboy stores and names the bytes as it does a layer's and knows nothing of a VM: the registers, the memory map and the meaning of each range are belljar's.

### Crossings to the host: the ring

5. **Crossings to the host go through a ring.** The sentry writes the call into a ring in shared memory, and a host thread answers it without an exit of the vCPU. `hvc` stays for a call that must wait, and for a fault.
   - **The ring is in the sentry's block, at `RING = 0x4010_0400`.** Its words are `seq` (0), `done` (8), `nr` (16), `a0` (24), `a1` (32), `a2` (40), `claimed` (48), `result` (56) and `parked` (64), each 8 bytes. The program cannot reach the sentry's block, so a forged request is impossible: a program's write to `RING` faults, with the ring on or off. A test checks that `RING` lies in the sentry's block and outside the program's range.
   - **The layout is held once,** in the `no_std` crate `belljar-ring`, which uses `core` only: the constants, the claim rule and the record of a write request (`nr`, the descriptor, the buffer and its length), decoded with checks. `belljar-sentry` and `belljar-hvf` both depend on it. A malformed record is `belljar_ring::Error::Malformed`, answered `-EIO`, never a panic.
   - **A request is claimed once.** Both sides claim it by compare-and-swap of `claimed` from `seq - 1` to `seq`, so a request is answered exactly once, even when answerers race.
   - **Only writes to descriptors 1 and 2 use the ring.** Every other forwarded call keeps the ordinary call. The ring is off unless the host sets `RING_ON` in the control block (default 0).
   - **The sentry's path.** For a forwarded write with the ring on, the sentry writes the request, then `seq`, with release order. If `parked` is set, it claims the request and makes the ordinary `hvc #0` write itself. Otherwise it waits for `done == seq` and reads `result`.
   - **The host's responder** spins for 5 us after its last request, sets `parked` (sequentially consistent), checks once more for a request, and parks, so an idle world costs no core. The 5 us is a constant of the adapter, not a setting. A fallback write within 5 us of the previous one wakes the thread, so a burst that starts while it sleeps returns to the ring and a lone call costs no wake. The thread copies the bytes from the program's memory into the same output as the ordinary write, so ordering holds.
   - **A failure is an answer, not a silence.** A responder that fails answers `-EIO` and sets `done`, so the guest sees an error and never hangs.

### Memory the host touches, and memory given back

6. **The host does not touch a page of guest memory before the guest has.** belljar loads a program by mapping its file, as for an image. A boundary call that makes the host read or write guest pages makes the second charge, so the adapter remaps the ranges the host touched onto themselves (`mach_vm_remap`), in batches.
   - **The batch is 256 KiB.** The host keeps the span of host pages its writes touched since the last remap and remaps it in one call when it reaches 256 KiB. A single write larger than that remaps at once. A touched range is rounded out to whole host pages and kept inside the region; an empty or out-of-region range touches nothing. At most 256 KiB of a world's touched pages (plus the last write) is unremapped at any moment.
   - **A remap is made only where the guest is stopped:** at an exit of the vCPU, or inside a ring answer before `done` is set. Nothing is remapped while the guest runs, and not when the responder parks. At the end of a world the ring's batch is remapped after its thread stops, and the vCPU's batch at `exit_group`. A failed remap is an error of the run on the vCPU's path, and answers `-EIO` on the ring's.
   - **The remap is an adapter behaviour.** `HvfPlatform` performs it inside a boundary write, on the host thread that served the call, before the next call is answered. It is not a method of `belljar::Platform`, so the core, the sentry, the other adapters and the contract every `Platform` passes are unchanged, and a caller of `run` sees the same outcome whether it runs or not. `HvfPlatform::with_remap(false)` and `with_footprint_probe` are a seam for measurements and tests, documented as such; by default the remap is on. A test runs a program that writes 56 MiB of its own memory in one call, with the remap off as the control and on, and fails with the remap disabled in the code.
7. **Freed memory leaves the VM in 2 MiB blocks, when it stays free.** The sentry gathers freed pages. When a whole 2 MiB block is free, the adapter unmaps it from the VM, marks it `MADV_FREE_REUSABLE`, and maps it again, which brings its footprint to 0. The contents may remain until the system takes the pages, so the sentry zeroes a page with `dc zva` when it hands it out again, as Linux requires of fresh memory. A freed block that is mapped again reads as zero. The heap that does this is in [ADR 2qux](2026-12-10-105108-2qux-guest-memory.md).
   - **A freed block stays warm until it has stayed free.** Giving a page back costs far more when it is used again than zeroing a warm page. So the sentry keeps freed blocks for its own allocations, and gives back only those above a **warm reserve of 64 MiB for each world** (the owner's choice), after the block has stayed **free for 250 ms**, and all of them when the world is idle or ends.
8. **The sentry's allocator fills whole 16 KiB host pages, and a kept VM keeps its warm memory.** A first touch costs the same whatever is done before it, so reusing warm memory is the only way around it.
9. **A spilled range of a layer becomes clean file pages.** After carboy spills a range of a layer to its file, the adapter takes that range out of the VM and maps the spilled file there privately. The written data stays readable, and costs no footprint of its own and no second charge. It is built only if a spilled 64 MiB range costs under 1 MiB of footprint after it, read back at the speed of a mapped image. The layer is in [ADR rncn](2026-12-10-165922-rncn-layer.md).

### Reading an image

10. **An image is mapped from its file, privately, and never copied.** A carboy image is mapped with `mmap` (`MAP_PRIVATE`), and the guest gets it read-only through its page tables and the hypervisor's mapping. Its pages are shared, through the page cache, by every world that maps it. The adapter has `carboy-fs` check an image once, on the host, before mapping it. The crate never panics, so a fault in an image is an error the sentry turns into `EIO`. A damaged image is refused before any world runs on it. The check covers structure: carboy's verification does not check file content against its digests, so a flipped byte in a file's data is not refused on the host. A verification of content is carboy's to add; belljar does not read the digests itself, since a second reader would be a second rule for them.
11. **The sentry answers a file call on an image from the image's tables, and allocates nothing for it.**
    - A file descriptor is a small `Copy` value in a table of fixed size. A file's slot holds its entry number, its bytes in the image and its offset; a folder's holds its number and its position. A read copies from the bytes the slot holds, with no lookup, and checks only the bytes it copies, so a read at a file's end touches no memory of the program. A listing in several calls resumes with carboy's constant-time `nth`. `getdents64` checks the program's buffer once. Open uses the entry carboy's `resolve` gives.
    - A path is read in place from the guest's memory and found in carboy's stored path index.
    - `getdents` returns entry numbers as the inode numbers. A file's inode number is its entry number in the image.
    - The read set is a bitmap in the world's own memory, with a bit for each entry. carboy defines its type, and when a bit is set.
    - A file call is dispatched before the checks other calls get.
12. **The sentry uses carboy's own code to read an image and write a layer,** with no copy of either format in belljar and no code that knows carboy's formats. It gives the crate the memory for a layer's pages and for a read set's buffer of misses, from the world's memory. carboy decides when a range is spilled, and names it; the adapter has `carboy-fs` write it on the host.
13. **carboy decides what a read is; belljar reports every access.** The sentry calls carboy's read set for each open, read, `stat` and lookup, and carboy sets the bits it defines. A lookup that finds nothing is recorded, with the path's hash, so a reuse that relied on a path's absence can be checked. belljar sizes the buffer for those misses. A read set whose buffer is too small is reported as incomplete, in a world's result, never as complete. belljar keeps no read set between runs: a world returns its read set and the caller keeps it.
14. **A lookup relative to a folder hashes only the name, and carboy resolves it.** A folder's descriptor slot holds its entry number and the hash state of its path. `openat` hands both and the name to carboy, which follows `.`, `..` and symlinks within the image. The sentry decides only what carboy leaves to it: a symlink whose target leaves the image, which it resolves against the world's other zones, and the Linux error for each outcome (`ENOENT`, `ELOOP`, `ENOTDIR`).
15. **A program sees the same inode number for an unchanged file after a refresh.** carboy keeps an unchanged path's entry number across a refresh of an image, and the sentry gives it as the inode number, so `git status` after a refresh that changed one file hashes one file.
16. **A guest's `mmap` of a file of an image points the guest's page tables at the image's pages,** read-only or private, with no copy ([ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md)). It rests on the footprint, not on speed: mapping does not halve a read's time, but a copy would charge a world the size of every file it maps, and programs map large files. Files of 16 KiB or more must start on a page boundary in carboy's image for this mapping to need no copy; carboy decides that and belljar asks for it.
17. **A world from a pool starts with the image's read set in the page cache.** Before a pooled world runs a program, the adapter asks the host to read ahead the parts of the image in a read set its caller gives, such as that program's last one, through the file and not a mapping, so nothing is charged twice. carboy turns the read set into byte ranges. It is built only if step 7 shows a gain of 5 ms or more on the first cold read of `ws-100000`.
18. **No fused call is offered to a guest.** No guest-side shim makes `open`, `read` and `close` one call, and no `getdents` returns bytes. It ties a program to belljar, and saves under 1% of the time of real programs; belljar runs unmodified programs.

### The sentry's speed on a call

19. **A system call's entry and return do not synchronize context, where the CPU allows it.** The adapter reads the vCPU's `ID_AA64MMFR1_EL1`. Where its field ExS (bits 47 to 44) is not 0, it clears `SCTLR_EL1.EIS` and `EOS`; otherwise both stay set, as they are RES1 there (`belljar_hvf::layout::sctlr`). **Any write of the sentry to a system register, or any change to its page tables, is followed by an explicit `isb` (and the barriers the architecture asks for) before it returns to the program.** `mmap` and `mprotect` of a file mapping are the first such changes.
20. **The sentry is built for `aarch64-unknown-none-softfloat`,** which uses the general registers only, as a kernel does, so a system call keeps the program's SIMD registers. It is built with `-strict-align`, since alignment checks are off in the sentry, and with LSE atomics, since the read set's atomics are far slower as load-exclusive and store-exclusive loops. `belljar-hvf`'s build script names the command that installs the target. It rebuilds the sentry when any crate the sentry links changes: its own sources, `belljar-linux` and carboy's core, and their manifests.
21. **The run's elapsed ticks are the guest's,** its end minus its start, both written by the sentry. The host's counter is not used, since the two clocks differ when the Mac sleeps.
22. **The test programs are built only for macOS on Apple silicon.** `belljar-testkit`'s build script builds them, and the crate gives them and the platform contract, only when the target is `aarch64-apple-darwin`; the fake platform exists everywhere. A build for Linux or Windows needs neither `clang` nor `ld.lld`, so Linux and Windows are built and linted, and the tests that need no hypervisor run there.
23. **carboy is a path dependency of its checkout beside belljar's,** `../../carboy/src`.

### The gates

A gate is a bound a measurement must meet. Each is measured with ledgerbook, on the terms stated, and its figures are results, not part of this ADR.

| Gate | Bound |
|---|---|
| A world's start on a kept VM, on the critical path | median 71 us, with the image checked once and the file kept open |
| A world that runs a program has an idle host thread | parked, not spinning: after the spin time with no request, `parked` is 1 |
| A crossing through the ring, in a burst (a guest of 100,000 writes of 8 bytes, host time minus an empty run) | median under 300 ns |
| A parked call (a guest writing with 20 us between writes, the host parked) | median under 2.5 us |
| A world calling less often than the spin time (writes 20 us apart), its host thread's CPU | under 1% of a core |
| Footprint after a boundary call that touched 56 MiB of guest pages, and its remap | within 1 MiB of its level before the host's read |
| A freed 2 MiB block | brings the footprint back down within 1 MiB |
| A program that frees and allocates 64 MiB in a loop | no more than 1 ms per loop, so its blocks stay warm |
| A page handed out again after a free | reads as zero |
| A 64 MiB image read whole | adds under 1 MiB of footprint; eight worlds reading one image add under 1 MiB each for it |
| The whole read of `ws-100000` in a world (400,000 calls) | median at most 520,000 ticks of the 24 MHz counter in a debug build (about 21.7 ms) |
| The read of `ws-1m` (1,000,000 files of 64 bytes, 100 to a folder), in a sealed world against the host walking the same folder, both warm | at most 1.25 times the host's |
| A guest's `mmap` of 1000 MiB of image files | adds under 2 MiB of footprint, and its warm read takes no longer than with `read` |
| A spilled 64 MiB range | under 1 MiB of footprint after it |
| A clone of 64 MiB | made in under 1 ms, charged within 1 MiB of what it writes |
| A pool of kept processes | gives a world in under 10 us; a waiting process costs under 3 MiB of footprint |
| `cargo build` of a project in a world, cold, against the host, with the toolchain and userland from packs | within 25% of the host's |

How the gates are measured:

- **A gate is kept when the work is measured, not moved afterwards.** A gate that a design cannot meet is restated only for a measured reason, and the change names what it replaces. The start gate of 71 us replaced a first gate of 1.2 us, which measured only the vCPU's reset and could not hold once a world's memory is cleared.
- **The walk's gate does not depend on the ring.** The walk makes a dozen VM exits and about 400,000 traps inside the guest, so what meets it is the cost of a trap and of the sentry's answer (decisions 11, 19, 20), not batching crossings.
- **Comparisons with another product** use these terms. RAM is compared by the process-tree footprint (`tree_peak_footprint`: the sum of the physical footprint of the sandbox process and every process below it, sampled every 5 ms; a lower bound; a run shorter than a few samples is read by its exact peak footprint). Peak resident memory is not the measure, since it counts file-backed pages. The read is compared with each product as it is designed: belljar reads in place, so it is compared with the other side reading in place, and with a microVM's copy; the host's own read is the floor. A build is compared with the same libc on both sides (glibc on the target `aarch64-unknown-linux-gnu`). A claim that belljar beats another product is made only on these cells, with the same measures.
- **The ws-1m comparison** is made by ledgerbook from one observation in both cells, not by hand from ticks against milliseconds. The check of an image, once for each image a process maps, is outside the read.
- **gvx is not adopted** as the Linux path; [ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md) rejects it for its Go code, its Seatbelt lockdown and its memory model.

### The build gate from packs

24. **The gate's root is composed from the packs, by the caller, into one image.** The userland pack is the root, the Rust pack's `cargo/` and `rustup/` go under `/usr/local`, and the projects under `/work`. Each pack is checked against its digest by keeping it in potion's store first, and the folder is packed by carboy. belljar gains no code for it: a world runs one image, and composing packs is its caller's work.
25. **The gate is measured** as a cold `cargo build --release --offline` of three projects on the host and in a world with a layer, interleaved, 10 runs each; and 100 cold builds of carboy in a row, each of which must end 0. The same world checks that `sh -c`, `ls` and `git status` from the userland pack run, with no guest image. The footprint of the build is not part of the gate.
    - **The gate counts every run.** A run that fails is a failure. The gate's script does not retry, because a retry would report a gate met while a program of the world is given a wrong command line.
    - **A change to the call path is measured first.** The walk's gate is measured on a quiet machine before the next change to the call path, since a loaded machine says nothing about a gate that sits near its limit.

### Measurement tools

26. **A counts build keeps the sentry's counts.** It is a Cargo feature, `counts`, of `belljar-cli`, `belljar-hvf`, `belljar-linux` and `belljar-sentry`; a build is `cargo build --features counts`. The sentry counts its lock (taken, waited for, held), its faults, its zeroing, its pool blocks, its image and layer copies, its file mappings named or copied, and its level 3 tables (29 counts, the table in `belljar_linux::counts`).
    - Every count is named by its index in `belljar_linux::counts::COUNTERS`, with its name and its unit. The sentry, the host and the schema read the same table. No event carries a number of its own.
    - The sentry writes the counts to the result block at the run's end, after the flag word (word 7), from word 8. The host reads them only when the flag is 1. A normal build writes the flag as 0 and no counts.
    - `run --json` prints them as `counts`, an object from each name to its value, only in a counts build. `belljar schema` describes the object, with each name and its unit, as an optional property. The schema is the same in both builds, and the reviewed snapshot is updated in the same change.
    - A normal build keeps nothing: every count is a function that does nothing and every tick it would read is the constant 0, so the optimiser removes them. No setting turns the counts on at run time; a build decides. A normal build's walk and `heap_loop` stay within their noise of the build before.
    - The feature is not named `profile`, which is the sampler's word (decision 27), and the counts are not samples.
27. **A platform may sample its worlds** to profile where the time goes, from outside the sentry: `HvfPlatform::with_samples(every)`. A host thread of the world wakes every `every` and stops each vCPU that is in a run then, with `hv_vcpus_exit`. The vCPU's own thread reads its program counter and its exception level, records them, and runs on. A stop the sampler did not ask for (the world's end, a cancel) is not a sample. It is off by default; a world without it pays nothing but a test of an `Option`.
    - The samples are counted by place: `HvfPlatform::last_profile()` gives the interval, the sampler's rounds and each program counter with its exception level and count (`sample::Profile`). The logic is in `sample.rs`, with no hypervisor, and is tested on every system.
    - The sentry's build writes its link map: `build.rs` builds the sentry with `-Clink-arg=-Map=OUT_DIR/sentry.map`, and `belljar_hvf::SENTRY_MAP` holds the map's text. The binary is unchanged by it, and one that does not use the constant does not carry it.
    - The example `profile` writes a profile as a folder, `samples.json` and `sentry.map`. The organisation's `pcprofile` tool names the function of each sample from the map and compares two profiles.
    - Only a vCPU that is in a run is asked for a sample, and a vCPU that has left its run never is. A sampled world's profile counts both program and sentry places, and at least half of the sentry's samples lie in a function of the map with a size.
28. **The measurements are specs run by ledgerbook,** kept with the product, so a gate is measured the same way each time. A spec's setup packs `ws-100000` with carboy's own `measure` example and writes the test programs to a fixed folder with `belljar-testkit`'s `programs` example, so a spec names a program by a path that stays the same.

## Consequences

- A world for each tool call is cheap, and an image costs a world no memory of its own, as on the host. Memory a guest frees goes back to the system, as [ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md) claims. A clone is charged only what it writes. Written data that has been spilled stops costing a world memory.
- A world reads 100,000 small files in a time within the walk gate, with no guest shim, because the sentry's fast path is small: a table of slots, a hash lookup and a copy.
- A program that does many calls stays bound by the hardware's trap and return. The sentry's own work is under the gate; what is left of a call is the hardware's.
- carboy's format is read by one piece of code, in the guest and on the host alike. A reuse that rests on a path's absence is checked, not assumed. Tools that keep inode numbers do not redo their work after a refresh.
- The program cannot reach the ring. A burst's write costs a fraction of an exit, and a world that never bursts costs no host core.
- A burst spins one core while it lasts, and a world that alternates a burst and a pause pays the wake after each pause. A host thread for each world's ring, and a spin time to tune.
- Up to 256 KiB of a world's touched pages is charged twice until the batch fills, and a burst's remaps add to its latency once for each 256 KiB. The remap runs on every boundary write, including small ones.
- The sentry and the host share a layout, checked by a test on both sides, and a flag in the control block.
- The sentry gives up the implicit `isb` on each call. A later sentry that changes a system register or a page table in a call must add the barrier itself (decision 19). The sentry needs the rustup target `aarch64-unknown-none-softfloat`.
- The sentry zeroes pages it hands out again. A world holds a warm reserve of 64 MiB while it runs. Under the default reserve a world whose arena is smaller never gives memory back during its run.
- The pool holds memory for each waiting process, and the work of keeping it.
- The guest stays slower than the host at what the hypervisor does for each page (a first touch, a first read of an image page) and at a crossing to the host.
- A guest's `mmap` of an image file needs page-table work in the sentry, and carboy's files of 16 KiB or more must start on a page boundary.
- belljar depends on a carboy crate built for a guest: `no_std`, no allocation, and a hash with a state that can be saved. A world's result carries its read set, which may be marked incomplete, and the caller keeps it. The read set grows by the lookups that find nothing, which a build makes by the thousand. Keeping entry numbers across a refresh constrains carboy's pack.
- Content damage in an image is not refused on the host until carboy offers a verification of content.
- Each pack is copied into the root of the build gate. A world that maps packs where they are kept, with no copy, needs several images in one world and a layer over them, which is carboy's to decide first. The build's footprint stays well above the host's.
- A counts build rebuilds the sentry with the feature and takes longer to build. A before-and-after comparison of a change to the counts needs the counts in both builds. A count of 0 means the event did not happen in that run. A normal build's counts are compiled out; their inlining is shown by the walk and `heap_loop` staying within noise, not by reading the machine code. Sampling costs the world an exit and a return for each sample, so a profile's own times are not compared with a run without it.
- Not verified: Linux and Windows behaviour (the sentry runs only on Hypervisor.framework; other systems are built and linted); other Macs and macOS versions; the programs' behaviour on a real Linux kernel as an oracle, which needs `clang` and `ld.lld` or a musl target in the crosscheck image.

## Alternatives considered

- **One process and one VM for each world.** Simpler, but each world pays a process start and its first VM. Rejected.
- **A pool built only with clone.** Not needed: processes started ahead give a world. Clone stays for snapshots.
- **Several worlds in one VM,** each in its own address space. The sentry would then be the only boundary between worlds, not the hardware. Rejected by the owner.
- **An `hvc` for every crossing.** No host thread, but four times the cost. Rejected.
- **The arguments of an `hvc` in a mailbox in memory.** No gain over reading the registers. Rejected.
- **A host thread that always spins.** The fastest, but a whole core for each world. Rejected.
- **A parked host thread woken for every call,** with or without the `hvc` answering it. Several microseconds a call, and the thread spins again after each one. Rejected.
- **A spin time of 50 us or more.** Saves a guest that calls every 5 to 50 us at most 11% of its time, for a whole core, against a gate of 1%. Rejected.
- **A host thread that waits with `wfe` on the ring's cache line.** Not measured; it saves power, not a core. Taken up only if an idle world's spinning shows in a measurement of power.
- **The ring in the program's memory.** A program could forge requests. Rejected.
- **Constants copied into the sentry and the host,** or the layout put in the `belljar` core. A copy drifts without a failing test, and the core is `std` while the sentry is `no_std`. Rejected.
- **Every forwarded call through the ring.** Only writes are measured, and other calls need their own argument rules. Rejected for now.
- **A `remap` method on the `Platform` port.** Every platform, the KVM and WHP ones too, would carry a call that means something only for Hypervisor.framework. Rejected.
- **The remap always on, with no seam.** The effect could not then be separated from the guest's own charge by a test. Rejected.
- **Remap by a thread beside the vCPU.** It races with the guest's writes. Rejected.
- **Accepting the second charge,** or no remap for the ring. A world that writes a great deal through the boundary is charged up to twice its memory. Rejected.
- **Touching or locking guest memory from the host before the guest uses it.** It makes the second charge. Rejected.
- **`madvise` on memory the VM maps,** to give it back. It gives nothing back. Rejected.
- **Replacing a freed block with fresh memory,** or giving a block back as soon as it is free. Replacing costs more than `MADV_FREE_REUSABLE` and zeroing; giving back at once costs about 14 times the zeroing of a warm page each time it is used again. Rejected.
- **Copying the image into guest memory,** or a private copy of an image for each world. Slower, and charged twice the image's size for each world. Rejected.
- **Reading the sharing of an image's pages from the system's free pages.** It cannot show sharing. Rejected as a measure.
- **Building the path index when an image is opened.** No change to carboy's format, but a world pays for it at every start. Rejected by carboy.
- **Reading large files through `read` only, and a guest's `mmap` as a copy.** Simple, but a copy charges a world the mapped file's size. Rejected; the owner may choose it.
- **A guest-side shim for fused calls.** Saves time only for a program that loads it. Rejected.
- **A reader of carboy's format written in belljar,** or writing the layer in belljar's sentry with carboy only reading. The format would be held by two pieces of code in two products. Rejected.
- **Setting a read-set bit on open only.** A reuse after a path appears is wrong. Rejected.
- **The sentry follows symlinks and `..` itself.** Each reader of an image would hold its own rules for links. Rejected.
- **Joining the folder's path and the name in a buffer of the slot.** A copy for each call and a limit on a path's length in the slot. Rejected, unless the hash's state proves too large for a slot.
- **An inode number derived from the path's hash.** Two paths can share it, which a program cannot tell from a hard link. Rejected.
- **Keeping a spilled range in guest memory.** The world pays twice for it after the spill. Rejected, if the spill mapping meets its bound.
- **Belljar keeps each program's last read set,** or no read-ahead. The first keeps data between runs; the second leaves every pooled world's first cold read on the disk. The read-ahead is kept if step 7 shows a gain of 5 ms or more, and dropped if it does not.
- **Saving and restoring the SIMD registers in the vectors.** About 512 bytes stored and loaded on every call, for a sentry that needs no SIMD. Rejected.
- **Keeping `EIS` and `EOS` set.** About 13 ns more on each call. Rejected: the sentry writes no system register in a call, and decision 19 keeps it correct later.
- **A fast path in the sentry for a name with no `/`.** Resolution is carboy's. Rejected.
- **Batching the traps through the ring.** The cost is the traps inside the guest, which a ring does not touch. Rejected.
- **Adding `clang` to the crosscheck image.** A tool change, and the programs run only on the Mac's platform today. Rejected for now.
- **Verifying image content in belljar.** The format and its digests are carboy's. Rejected.
- **Restating a gate after its result,** or keeping the first start gate and recording it as missed. The first leaves no gate; the second leaves the design without a gate it can meet. The 71 us gate replaces the first because the first measured something the design no longer does. The resident variant that starts faster holds 64 MiB while idle and was rejected in [ADR jup3](2026-12-10-105750-jup3-kept-region-and-image.md); a smaller region changes the machine definition, which is a separate decision ([ADR jup3](2026-12-10-105750-jup3-kept-region-and-image.md)).
- **Comparing RAM by peak resident memory, the read only with a copy on every side, or the build on musl.** Peak resident counts file-backed pages; a copy-only read measures a cost belljar does not have; the libc alone changes a build by tens of percent. Rejected.
- **Changing another product so that a run does not copy the workspace,** or using the host's Rust for both sides. The copy is that product's design, and the other side runs its command in a container. Rejected.
- **Comparing in ticks against the host's milliseconds by hand.** A comparison is made by ledgerbook. Rejected.
- **Keeping the gate's root copied from a Linux container.** It met the speed part but not "from packs". Rejected.
- **Several images in a world, one for each pack.** No copy, and the right shape later, but it needs a layer over several images in carboy first. Not taken now.
- **Keeping the counts in an external patch,** in a profiling tool, or as text on standard error. A patch goes stale and nothing tests it; a tool outside the sentry would have to parse or patch it; text must be parsed by ledgerbook and is not in the schema. Rejected.
- **Counts always compiled in and turned on by a flag,** or a feature named `sample`. A normal build would pay for the counts, and the counts are not samples. Rejected.
- **Counting in the sentry at each function's entry and exit,** reading the vCPU's registers from the sampler's thread, or a host profiler. Counting changes the code measured and names only what is instrumented; the framework allows a register read only on the vCPU's own thread; a host profiler sees the vCPU's thread in `hv_vcpu_run`, not the guest's code. Rejected.
- **Naming the functions in belljar.** A map's format and a profile's comparison are a tool's job and fit any program linked by `ld.lld`. Rejected by the owner.
