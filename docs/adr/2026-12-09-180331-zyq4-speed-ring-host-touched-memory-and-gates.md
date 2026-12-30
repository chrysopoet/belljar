+++
id = "chrysopoet/belljar/zyq4"
area = "quality"
needs = ["chrysopoet/belljar/4bc4", "chrysopoet/belljar/x397"]

[[claim]]
id = "c4"
text = "A ring answer carries the same bytes as the ordinary call"
check = "test crates/belljar-hvf/tests/ring.rs::the_ring_carries_the_same_bytes_as_the_ordinary_call"

[[claim]]
id = "c5"
text = "The ring's host thread parks when idle, and calls still arrive after it has parked"
check = "test crates/belljar-hvf/tests/ring.rs::the_host_thread_parks_when_idle_and_the_calls_still_arrive"

[[claim]]
id = "c6"
text = "A request on the ring is claimed by exactly one answerer, even when answerers race"
check = "test crates/belljar-ring/src/lib.rs::concurrent_claims_give_each_request_to_one_answerer"

[[claim]]
id = "c7"
text = "The batch is remapped once it reaches the batch size"
check = "test crates/belljar-hvf/src/batch.rs::the_batch_is_remapped_once_it_reaches_the_batch_size"

[[claim]]
id = "c8"
text = "Writes below the batch size remap nothing"
check = "test crates/belljar-hvf/src/batch.rs::writes_below_the_batch_size_remap_nothing"

[[claim]]
id = "c9"
text = "A touched range is rounded out to whole host pages and kept inside the region"
check = "test crates/belljar-hvf/src/mac.rs::a_range_is_rounded_out_to_host_pages_and_kept_in_the_region"

[[claim]]
id = "c22"
text = "The ring is nine words inside the sentry's block, outside the program's range"
check = "test crates/belljar-ring/src/lib.rs::the_layout_is_one_page_of_nine_words_in_the_sentrys_block"

[[claim]]
id = "c23"
text = "A request is claimed once"
check = "test crates/belljar-ring/src/lib.rs::a_request_is_claimed_once"

[[claim]]
id = "c24"
text = "A write to descriptor 1 or 2 is carried by the ring"
check = "test crates/belljar-ring/src/lib.rs::a_write_to_one_or_two_in_the_program_is_carried"

[[claim]]
id = "c25"
text = "A request the ring does not carry is refused rather than guessed"
check = "test crates/belljar-ring/src/lib.rs::a_request_outside_the_ring_carries_is_refused_not_guessed"

[[claim]]
id = "c26"
text = "A malformed request is refused, and no request makes the ring panic"
check = "test crates/belljar-ring/src/lib.rs::any_request_is_either_carried_or_refused_and_never_panics"

[[claim]]
id = "c27"
text = "A program's write to the ring faults, with the ring on or off"
check = "test crates/belljar-hvf/tests/ring.rs::a_program_cannot_forge_a_request_on_the_ring"

[[claim]]
id = "c28"
text = "An idle world's ring thread is parked after the spin time, and a call still arrives"
check = "test crates/belljar-hvf/tests/ring.rs::the_host_thread_parks_when_idle_and_the_calls_still_arrive"

[[claim]]
id = "c29"
text = "The batch is remapped once it reaches the batch size, and a single write of that size is remapped at once"
check = "test crates/belljar-hvf/src/batch.rs::a_single_write_of_the_batch_size_is_remapped_at_once"

[[claim]]
id = "c30"
text = "Writes that stay below the batch size remap nothing"
check = "test crates/belljar-hvf/src/batch.rs::writes_below_the_batch_size_remap_nothing"

[[claim]]
id = "c31"
text = "Writes far apart share one span, which is remapped whole"
check = "test crates/belljar-hvf/src/batch.rs::writes_far_apart_share_one_span"

[[claim]]
id = "c32"
text = "An empty or out-of-region write touches nothing"
check = "test crates/belljar-hvf/src/batch.rs::an_empty_or_outside_write_touches_nothing"

[[claim]]
id = "c33"
text = "An empty range remaps nothing"
check = "test crates/belljar-hvf/src/mac.rs::an_empty_range_remaps_nothing"

[[claim]]
id = "c35"
text = "Each count has its own name and unit, and all of them fit the result block"
check = "test crates/belljar-linux/src/counts.rs::the_names_are_unique_and_fit_the_result_block"

[[claim]]
id = "c36"
text = "A build without the counts feature keeps no count"
check = "test crates/belljar-linux/src/counts.rs::a_build_without_the_feature_keeps_nothing"

[[claim]]
id = "c37"
text = "A counts build adds to a count and keeps the largest value of a peak count"
check = "test crates/belljar-linux/src/counts.rs::a_build_with_the_feature_adds_and_keeps_the_largest"

[[claim]]
id = "c38"
text = "A build without the counts feature reports no counts"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_build_without_the_feature_reports_no_counts"

[[claim]]
id = "c39"
text = "run --json output carries the fields its schema names, and the sentry's counts appear only in a counts build"
check = "test crates/belljar-cli/tests/cli.rs::json_output_matches_the_schema_it_names"

[[claim]]
id = "c40"
text = "The schema command's output equals its reviewed snapshot"
check = "test crates/belljar-cli/tests/cli.rs::the_schema_is_the_reviewed_snapshot"

[[claim]]
id = "c41"
text = "Only a vCPU that is in a run is asked for a sample, and only a stop that was asked for is counted as one"
check = "test crates/belljar-hvf/src/sample.rs::only_a_vcpu_in_a_run_is_asked_and_only_an_asked_stop_is_a_sample"

[[claim]]
id = "c42"
text = "A vCPU that has left its run is never asked for a sample"
check = "test crates/belljar-hvf/src/sample.rs::a_vcpu_out_of_its_run_is_not_asked"

[[claim]]
id = "c43"
text = "A profile counts each program counter with its exception level, and an ended sampler takes no further round"
check = "test crates/belljar-hvf/src/sample.rs::the_profile_counts_each_place_and_ends_when_told"

[[claim]]
id = "c44"
text = "A sampled world's profile counts both program and sentry places, and the sentry's link map names its functions"
check = "test crates/belljar-hvf/tests/samples.rs::the_sampler_sees_the_program_and_the_sentry_in_its_functions"

[[claim]]
id = "c45"
text = "A world run without a sampler gives no profile"
check = "test crates/belljar-hvf/tests/samples.rs::without_a_sampler_there_is_no_profile"

[[claim]]
id = "c46"
text = "A cold `cargo build` of carboy, fsworkload and prmerge, each in a world whose root is potion's userland and Rust packs alone, is within 25% of the host's"
check = "command ledgerbook compare --measurement belljar-packs-build --observation wall_time --a host-carboy --b world-carboy --require-not-worse world-carboy --tolerance 25 && ledgerbook compare --measurement belljar-packs-build --observation wall_time --a host-fsworkload --b world-fsworkload --require-not-worse world-fsworkload --tolerance 25 && ledgerbook compare --measurement belljar-packs-build --observation wall_time --a host-prmerge --b world-prmerge --require-not-worse world-prmerge --tolerance 25"

[[claim]]
id = "c47"
text = "100 cold builds of carboy in a row, in a world whose root is potion's userland and Rust packs alone, each end 0"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-packs-reliability"

[[claim]]
id = "c48"
text = "In the build gate's world of potion's packs, `sh -c`, `ls` and `git status` from the userland pack run, with no guest image"
check = "command bash crates/belljar-hvf/measurements/worlds/archive.sh --measurement belljar-packs-userland"

[[claim]]
id = "c49"
text = "The whole read of ws-100000 in a world is faster than the host's read of the same tree from its folder with its own calls, both warm, with spreads that do not overlap"
check = "command ledgerbook compare --measurement belljar-whole-read-host --observation total_ms --a host --b world --require-better world"

[[claim]]
id = "c50"
text = "The fake platform passes the part of the platform contract that runs no program, on every system"
check = "test crates/belljar-testkit/src/lib.rs::the_scripted_platform_passes_the_refusals_of_the_contract"
+++
# Speed: the ring, the memory the host touches, and the measured gates

## Context

- belljar must be faster and smaller than a microVM and near the host on what a build does ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A world with no guest kernel starts fast and holds little memory, so what is left is the cost of a start, of a crossing to the host, of guest memory on Hypervisor.framework, and of reading an image.
- A first touch of a host page costs the same whatever is done before it. A page the host reads or writes in guest memory is charged a second time to the process. A shared mapping is refused by the hypervisor.
- A world's read of an image is dominated by the system calls of the guest: a call is a trap into the sentry and the sentry's answer. A crossing to the host is rare by comparison.
- The program that runs in a world can write all of its own memory, but not the sentry's block.
- Speed claims are only as good as the terms they are measured on. Every gate below has a bound; the measured figures are in results.

## Current State

### Crossings to the host: the ring

1. **Crossings to the host go through a ring.** The sentry writes the call into a ring in shared memory, and a host thread answers it without an exit of the vCPU. `hvc` stays for a call that must wait, and for a fault.
   - **The ring is in the sentry's block, at `RING = 0x4010_0400`.** Its words are `seq` (0), `done` (8), `nr` (16), `a0` (24), `a1` (32), `a2` (40), `claimed` (48), `result` (56) and `parked` (64), each 8 bytes. The program cannot reach the sentry's block, so a forged request is impossible: a program's write to `RING` faults, with the ring on or off. A test checks that `RING` lies in the sentry's block and outside the program's range.
   - **The layout is held once,** in the `no_std` crate `belljar-ring`, which uses `core` only: the constants, the claim rule and the record of a write request (`nr`, the descriptor, the buffer and its length), decoded with checks. `belljar-sentry` and `belljar-hvf` both depend on it. A malformed record is `belljar_ring::Error::Malformed`, answered `-EIO`, never a panic.
   - **A request is claimed once.** Both sides claim it by compare-and-swap of `claimed` from `seq - 1` to `seq`, so a request is answered exactly once, even when answerers race.
   - **Only writes to descriptors 1 and 2 use the ring,** and only from the first address space ([ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)). Every other forwarded call keeps the ordinary call. The ring is off unless the host sets `RING_ON` in the control block (default 0).
   - **The sentry's path.** For a forwarded write with the ring on, the sentry writes the request, then `seq`, with release order. If `parked` is set, it claims the request and makes the ordinary `hvc #0` write itself. Otherwise it waits for `done == seq` and reads `result`.
   - **The host's responder** spins for 5 us after its last request, sets `parked` (sequentially consistent), checks once more for a request, and parks, so an idle world costs no core. The 5 us is a constant of the adapter, not a setting. A fallback write within 5 us of the previous one wakes the thread, so a burst that starts while it sleeps returns to the ring and a lone call costs no wake. The thread copies the bytes from the program's memory into the same output as the ordinary write, so ordering holds.
   - **A failure is an answer, not a silence.** A responder that fails answers `-EIO` and sets `done`, so the guest sees an error and never hangs.

### Memory the host touches

2. **The host does not touch a page of guest memory before the guest has.** belljar loads a program by mapping its file, as for an image. A boundary call that makes the host read or write guest pages makes the second charge, so the adapter remaps the ranges the host touched onto themselves (`mach_vm_remap`), in batches.
   - **The batch is 256 KiB.** The host keeps the span of host pages its writes touched since the last remap and remaps it in one call when it reaches 256 KiB. A single write larger than that remaps at once. A touched range is rounded out to whole host pages and kept inside the region; an empty or out-of-region range touches nothing. At most 256 KiB of a world's touched pages (plus the last write) is unremapped at any moment.
   - **A remap is made only where the guest is stopped:** at an exit of the vCPU, or inside a ring answer before `done` is set. Nothing is remapped while the guest runs, and not when the responder parks. At the end of a world the ring's batch is remapped after its thread stops, and the vCPU's batch at `exit_group`. A failed remap is an error of the run on the vCPU's path, and answers `-EIO` on the ring's.
   - **The remap is an adapter behaviour.** `HvfPlatform` performs it inside a boundary write, on the host thread that served the call, before the next call is answered. It is not a method of `belljar::Platform`, so the core, the sentry, the other adapters and the contract every `Platform` passes are unchanged, and a caller of `run` sees the same outcome whether it runs or not. `HvfPlatform::with_remap(false)` and `with_footprint_probe` are a seam for measurements and tests, documented as such; by default the remap is on. A test runs a program that writes 56 MiB of its own memory in one call, with the remap off as the control and on, and fails with the remap disabled in the code.
3. **Warm memory is reused.** A first touch costs the same whatever is done before it, so reusing warm memory is the only way around it: the sentry's allocator fills whole 16 KiB host pages, a kept VM keeps its warm memory ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)), and freed blocks stay warm up to a reserve ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)).
4. **No fused call is offered to a guest.** No guest-side shim makes `open`, `read` and `close` one call, and no `getdents` returns bytes. It ties a program to belljar, and saves under 1% of the time of real programs; belljar runs unmodified programs.

### The sentry's speed on a call

5. **A system call's entry and return do not synchronize context, where the CPU allows it.** The adapter reads the vCPU's `ID_AA64MMFR1_EL1`. Where its field ExS (bits 47 to 44) is not 0, it clears `SCTLR_EL1.EIS` and `EOS`; otherwise both stay set, as they are RES1 there (`belljar_hvf::layout::sctlr`). **Any write of the sentry to a system register, or any change to its page tables, is followed by an explicit `isb` (and the barriers the architecture asks for) before it returns to the program.** `mmap` and `mprotect` of a file mapping make such changes.
6. **The sentry is built for `aarch64-unknown-none-softfloat`,** which uses the general registers only, as a kernel does, so a system call keeps the program's SIMD registers. It is built with `-strict-align`, since alignment checks are off in the sentry, and with LSE atomics, since the read set's atomics are far slower as load-exclusive and store-exclusive loops. `belljar-hvf`'s build script names the command that installs the target. It rebuilds the sentry when any crate the sentry links changes: its own sources, `belljar-linux` and carboy's core, and their manifests.
7. **The run's elapsed ticks are the guest's,** its end minus its start, both written by the sentry. The host's counter is not used, since the two clocks differ when the Mac sleeps.
8. **The test programs are built only for macOS on Apple silicon.** `belljar-testkit`'s build script builds them, and the crate gives them and the part of the platform contract that runs them, only when the target is `aarch64-apple-darwin`. The fake platform, and the part of the contract that runs no program (what a platform refuses before a world runs), exist everywhere, and the fake passes that part. A build for Linux or Windows needs neither `clang` nor `ld.lld`, so Linux and Windows are built and linted, and the tests that need no hypervisor run there.

### The gates

A gate is a bound a measurement must meet. Each is measured with ledgerbook, on the terms stated, and its figures are results, not part of this ADR.

| Gate | Bound |
|---|---|
| A world's start on a kept VM, on the critical path ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)) | median 71 us, with the image checked once and the file kept open |
| A world that runs a program has an idle host thread | parked, not spinning: after the spin time with no request, `parked` is 1 |
| A crossing through the ring, in a burst (a guest of 100,000 writes of 8 bytes, host time minus an empty run) | median under 300 ns |
| A parked call (a guest writing with 20 us between writes, the host parked) | median under 2.5 us |
| A world calling less often than the spin time (writes 20 us apart), its host thread's CPU | under 1% of a core |
| Footprint after a boundary call that touched 56 MiB of guest pages, and its remap | within 1 MiB of its level before the host's read |
| A freed 2 MiB block ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)) | brings the footprint back down within 1 MiB |
| A program that frees and allocates 64 MiB in a loop | no more than 1 ms per loop, so its blocks stay warm |
| A page handed out again after a free | reads as zero |
| A 64 MiB image read whole | adds under 1 MiB of footprint; eight worlds reading one image add under 1 MiB each for it |
| The whole read of `ws-100000` in a world (400,000 calls) | median at most 520,000 ticks of the 24 MHz counter in a debug build (about 21.7 ms) |
| The same read in a world, against the host reading the same tree from its folder with its own calls, both warm | faster than the host's, the spreads apart |
| The read of `ws-1m` (1,000,000 files of 64 bytes, 100 to a folder), in a sealed world against the host walking the same folder, both warm | at most 1.25 times the host's |
| A guest's `mmap` of 1000 MiB of image files ([ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md)) | adds under 2 MiB of footprint, and its warm read takes no longer than with `read` |
| A spilled 64 MiB range of a layer ([ADR rncn](2026-12-10-165922-rncn-layer.md)) | under 1 MiB of footprint after it |
| `cargo build` of a project in a world, cold, against the host, with the toolchain and userland from packs | within 25% of the host's |

How the gates are measured:

- **A gate is kept when the work is measured, not moved afterwards.** A gate that a design cannot meet is restated only for a measured reason, and the change names what it replaces.
- **The walk's gate does not depend on the ring.** The walk makes a dozen VM exits and about 400,000 traps inside the guest, so what meets it is the cost of a trap and of the sentry's answer (the file calls of [ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md), decisions 5 and 6), not batching crossings.
- **Comparisons with another product** use these terms. RAM is compared by the process-tree footprint (`tree_peak_footprint`: the sum of the physical footprint of the sandbox process and every process below it, sampled every 5 ms; a lower bound; a run shorter than a few samples is read by its exact peak footprint). Peak resident memory is not the measure, since it counts file-backed pages. The read is compared with each product as it is designed: belljar reads in place, so it is compared with the other side reading in place, and with a microVM's copy; the host's own read is the floor. A build is compared with the same libc on both sides (glibc on the target `aarch64-unknown-linux-gnu`). A claim that belljar beats another product is made only on these cells, with the same measures.
- **carboy's estimate for the whole read,** 18.3 ms from 35 ns a call (carboy ADR k7qa), is a target for the cost of a call, not a gate: the calls in a world cost more than that, and the speed of a call is the work of the plan.
- **The ws-1m comparison** is made by ledgerbook from one observation in both cells, not by hand from ticks against milliseconds. The check of an image, once for each image a process maps, is outside the read.

### The build gate from packs

9. **The gate's root is composed from the packs, by the caller, into one image.** The userland pack is the root, the Rust pack's `cargo/` and `rustup/` go under `/usr/local`, and the projects under `/work`. Each pack is checked against its digest by keeping it in potion's store first, and the folder is packed by carboy. belljar gains no code for it: a world runs one image, and composing packs is its caller's work.
10. **The gate is measured** as a cold `cargo build --release --offline` of three projects on the host and in a world with a layer, interleaved, at least 10 runs each; and 100 cold builds of carboy in a row, each of which must end 0. The same world checks that `sh -c`, `ls` and `git status` from the userland pack run, with no guest image. The footprint of the build is not part of the gate.
    - **The gate counts every run.** A run that fails is a failure. The gate's script does not retry, because a retry would report a gate met while a program of the world is given a wrong command line.
    - **belljar is signed once.** The gate's scripts sign each belljar once in the spec's setup, not before every run, so the world column measures belljar and not macOS's check of a new signature.
    - **The world's toolchain is the packs' alone:** `cargo` and `rustc` from the Rust pack, and the userland pack's `cc` (gcc) and `ld` as the linker. The host builds with its own toolchain and linker, as a developer does.
    - **Each run records the machine's load** when it started, so a gate measured on a busy machine says so.
    - After scope and signal checks, close uses the common descriptor release and reads of immutable regular files go directly to the image reader. A walk can reuse the next entry from the last image directory listing for a regular file with the same parent and exact single name. Record the lookup on a hit. Resolve links, other paths and misses normally. The hint holds no guest memory and confers no permissions.
    - **A change to the call path is measured first.** The walk's gate is measured on a quiet machine before the next change to the call path, since a loaded machine says nothing about a gate that sits near its limit.

### Measurement tools

11. **A counts build keeps the sentry's counts.** It is a Cargo feature, `counts`, of `belljar-cli`, `belljar-hvf`, `belljar-linux` and `belljar-sentry`; a build is `cargo build --features counts`. The sentry counts its lock (taken, waited for, held), its faults, its zeroing, its pool blocks, its image and layer copies, its file mappings named or copied, and its level 3 tables (the table in `belljar_linux::counts`).
    - Count live blocks by origin at the first maximum. A block keeps the origin of its first allocation until its last holder releases it. Attribute translation faults to the current address span, including adjacent mappings already merged by the heap. Keep copies, slot backing and level three tables separate. A block allocated inside a system call is charged to that call. The breakdown counts blocks in use, excluding free warm blocks. It does not measure resident bytes.
    - Every count is named by its index in `belljar_linux::counts::COUNTERS`, with its name and its unit. The sentry, the host and the schema read the same table. No event carries a number of its own.
    - The sentry writes the counts to the result block at the run's end, after the flag word (word 7), from word 8. The host reads them only when the flag is 1. A normal build writes the flag as 0 and no counts.
    - `run --json` prints them as `counts`, an object from each name to its value, only in a counts build. `belljar schema` describes the object, with each name and its unit, as an optional property. The schema is the same in both builds, and the reviewed snapshot is updated in the same change.
    - A normal build keeps nothing: every count is a function that does nothing and every tick it would read is the constant 0, so the optimiser removes them. No setting turns the counts on at run time; a build decides. A normal build's walk and `heap_loop` stay within their noise of a build without the counts code.
    - The feature is not named `profile`, which is the sampler's word (decision 12), and the counts are not samples.
12. **A platform may sample its worlds** to profile where the time goes, from outside the sentry: `HvfPlatform::with_samples(every)`. A host thread of the world wakes every `every` and stops each vCPU that is in a run then, with `hv_vcpus_exit`. The vCPU's own thread reads its program counter and its exception level, records them, and runs on. A stop the sampler did not ask for (the world's end, a cancel) is not a sample. It is off by default; a world without it pays nothing but a test of an `Option`.
    - The samples are counted by place: `HvfPlatform::last_profile()` gives the interval, the sampler's rounds and each program counter with its exception level and count (`sample::Profile`). The logic is in `sample.rs`, with no hypervisor, and is tested on every system.
    - The sentry's build writes its link map: `build.rs` builds the sentry with `-Clink-arg=-Map=OUT_DIR/sentry.map`, and `belljar_hvf::SENTRY_MAP` holds the map's text. The binary is unchanged by it, and one that does not use the constant does not carry it.
    - The example `profile` writes a profile as a folder, `samples.json` and `sentry.map`. The organisation's `pcprofile` tool names the function of each sample from the map and compares two profiles.
    - Only a vCPU that is in a run is asked for a sample, and a vCPU that has left its run never is. A sampled world's profile counts both program and sentry places, and at least half of the sentry's samples lie in a function of the map with a size.
13. **The measurements are specs run by ledgerbook,** kept with the product, so a gate is measured the same way each time. A spec's setup packs `ws-100000` with carboy's own `measure` example and writes the test programs to a fixed folder with `belljar-testkit`'s `programs` example, so a spec names a program by a path that stays the same.

## Consequences

- A world reads 100,000 small files in a time within the walk gate, with no guest shim, because the sentry's fast path is small.
- A program that does many calls stays bound by the hardware's trap and return. The sentry's own work is under the gate; what is left of a call is the hardware's.
- The program cannot reach the ring. A burst's write costs a fraction of an exit, and a world that never bursts costs no host core.
- A burst spins one core while it lasts, and a world that alternates a burst and a pause pays the wake after each pause. A host thread for each world's ring, and a spin time to tune.
- Up to 256 KiB of a world's touched pages is charged twice until the batch fills, and a burst's remaps add to its latency once for each 256 KiB. The remap runs on every boundary write, including small ones.
- The sentry and the host share a layout, checked by a test on both sides, and a flag in the control block.
- The sentry gives up the implicit `isb` on each call. A sentry that changes a system register or a page table in a call adds the barrier itself (decision 5). The sentry needs the rustup target `aarch64-unknown-none-softfloat`.
- The guest stays slower than the host at what the hypervisor does for each page (a first touch, a first read of an image page) and at a crossing to the host.
- Each pack is copied into the root of the build gate. The build's footprint stays well above the host's.
- A counts build rebuilds the sentry with the feature and takes longer to build. A before-and-after comparison of a change to the counts needs the counts in both builds. A count of 0 means the event did not happen in that run. A normal build's counts are compiled out; their inlining is shown by the walk and `heap_loop` staying within noise, not by reading the machine code. Sampling costs the world an exit and a return for each sample, so a profile's own times are not compared with a run without it.
- Not verified: Linux and Windows behaviour (the sentry runs only on Hypervisor.framework; other systems are built and linted); other Macs and macOS versions; the programs' behaviour on a real Linux kernel as an oracle, which needs `clang` and `ld.lld` or a musl target in the crosscheck image.

## Alternatives considered

- **An `hvc` for every crossing.** No host thread, but four times the cost. Rejected.
- **The arguments of an `hvc` in a mailbox in memory.** No gain over reading the registers. Rejected.
- **A host thread that always spins.** The fastest, but a whole core for each world. Rejected.
- **A parked host thread woken for every call,** with or without the `hvc` answering it. Several microseconds a call, and the thread spins again after each one. Rejected.
- **A spin time of 50 us or more.** Saves a guest that calls every 5 to 50 us at most 11% of its time, for a whole core, against a gate of 1%. Rejected.
- **A host thread that waits with `wfe` on the ring's cache line.** Not measured; it saves power, not a core. Rejected while no measurement of power shows an idle world's spinning.
- **The ring in the program's memory.** A program could forge requests. Rejected.
- **Constants copied into the sentry and the host,** or the layout put in the `belljar` core. A copy drifts without a failing test, and the core is `std` while the sentry is `no_std`. Rejected.
- **Every forwarded call through the ring.** Only writes are measured, and other calls need their own argument rules. Rejected.
- **A `remap` method on the `Platform` port.** Every platform, the KVM and WHP ones too, would carry a call that means something only for Hypervisor.framework. Rejected.
- **The remap always on, with no seam.** The effect could not then be separated from the guest's own charge by a test. Rejected.
- **Remap by a thread beside the vCPU.** It races with the guest's writes. Rejected.
- **Accepting the second charge,** or no remap for the ring. A world that writes a great deal through the boundary is charged up to twice its memory. Rejected.
- **Touching or locking guest memory from the host before the guest uses it.** It makes the second charge. Rejected.
- **A guest-side shim for fused calls.** Saves time only for a program that loads it. Rejected.
- **Saving and restoring the SIMD registers in the vectors.** About 512 bytes stored and loaded on every call, for a sentry that needs no SIMD. Rejected.
- **Keeping `EIS` and `EOS` set.** About 13 ns more on each call. Rejected: the sentry writes no system register in a call, and decision 5 keeps it correct.
- **Batching the traps through the ring.** The cost is the traps inside the guest, which a ring does not touch. Rejected.
- **Adding `clang` to the crosscheck image.** A tool change, and the programs run only on the Mac's platform. Rejected.
- **A start gate of 1.2 us.** It measured only the vCPU's reset, and cannot hold once a world's memory is cleared, since a world that runs a program makes at least two VM exits. Rejected; the 71 us gate measures the start the design makes.
- **Restating a gate after its result,** or keeping a gate the design cannot meet and recording it as missed. The first leaves no gate; the second leaves the design without a gate it can meet. Rejected.
- **Comparing RAM by peak resident memory, the read only with a copy on every side, or the build on musl.** Peak resident counts file-backed pages; a copy-only read measures a cost belljar does not have; the libc alone changes a build by tens of percent. Rejected.
- **Changing another product so that a run does not copy the workspace,** or using the host's Rust for both sides. The copy is that product's design, and the other side runs its command in a container. Rejected.
- **Comparing in ticks against the host's milliseconds by hand.** A comparison is made by ledgerbook. Rejected.
- **Keeping the gate's root copied from a Linux container.** It met the speed part but not "from packs". Rejected.
- **Keeping the counts in an external patch,** in a profiling tool, or as text on standard error. A patch goes stale and nothing tests it; a tool outside the sentry would have to parse or patch it; text must be parsed by ledgerbook and is not in the schema. Rejected.
- **Counts always compiled in and turned on by a flag,** or a feature named `sample`. A normal build would pay for the counts, and the counts are not samples. Rejected.
- **Counting in the sentry at each function's entry and exit,** reading the vCPU's registers from the sampler's thread, or a host profiler. Counting changes the code measured and names only what is instrumented; the framework allows a register read only on the vCPU's own thread; a host profiler sees the vCPU's thread in `hv_vcpu_run`, not the guest's code. Rejected.
- **Naming the functions in belljar.** A map's format and a profile's comparison are a tool's job and fit any program linked by `ld.lld`. Rejected by the owner.
