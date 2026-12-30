+++
id = "chrysopoet/belljar/jup3"
area = "data"
needs = ["chrysopoet/belljar/zyq4", "chrysopoet/belljar/x397", "chrysopoet/belljar/2qux"]

[[claim]]
id = "c1"
text = "A world on an image the platform has already checked runs with the same output"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_second_world_on_the_same_platform_runs_clean"

[[claim]]
id = "c2"
text = "Damage made in place over a checked image is refused on the next world"
check = "test crates/belljar-hvf/tests/hypervisor.rs::an_image_damaged_in_place_after_a_passing_world_is_checked_again"

[[claim]]
id = "c3"
text = "Damage put over a checked image by rename is refused on the next world"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_damaged_image_renamed_over_a_passing_one_is_checked_again"

[[claim]]
id = "c4"
text = "A world leaves no memory behind for the next world on the same platform"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"

[[claim]]
id = "c5"
text = "A world on another image reads that image, after a world on a kept image"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_on_another_image_after_a_kept_one_reads_its_own"

[[claim]]
id = "c6"
text = "After a world faults, the platform runs the next world"
check = "test crates/belljar-hvf/tests/threads.rs::a_thread_that_faults_ends_the_world_with_the_fault"

[[claim]]
id = "c7"
text = "A world on another image unmaps the kept image and reads its own"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_on_another_image_after_a_kept_one_reads_its_own"

[[claim]]
id = "c8"
text = "A clear zeroes every page that holds bytes and faults in no other page"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_held_pages_and_faults_in_no_other"

[[claim]]
id = "c9"
text = "A clear that fails is reported as a host error, and no panic reaches the caller"
check = "test crates/belljar-hvf/src/mac.rs::a_failed_clear_is_a_host_error_and_not_a_panic"

[[claim]]
id = "c10"
text = "A program starts with every register clear"
check = "test crates/belljar-hvf/tests/start.rs::a_program_starts_with_every_register_clear"

[[claim]]
id = "c11"
text = "A world after one that filled its registers starts clear, and so does a thread on a kept vCPU"
check = "test crates/belljar-hvf/tests/start.rs::a_world_after_one_that_filled_its_registers_starts_clear"

[[claim]]
id = "c12"
text = "A thread starts with its parent's SIMD registers"
check = "test crates/belljar-hvf/tests/start.rs::a_thread_starts_with_its_parents_simd_registers"

[[claim]]
id = "c13"
text = "Two programs in turn at the same addresses each run their own code"
check = "test crates/belljar-hvf/tests/start.rs::programs_in_turn_at_the_same_addresses_each_run_their_own_code"

[[claim]]
id = "c14"
text = "Jobs in turn reuse one kept vCPU"
check = "test crates/belljar-hvf/src/spares.rs::jobs_in_turn_reuse_one_spare"

[[claim]]
id = "c15"
text = "Jobs at once each get a vCPU, up to the limit"
check = "test crates/belljar-hvf/src/spares.rs::jobs_at_once_make_a_spare_each_up_to_the_limit"

[[claim]]
id = "c16"
text = "At the limit a job waits for a vCPU to come free"
check = "test crates/belljar-hvf/src/spares.rs::at_the_limit_a_job_waits_for_a_spare_to_come_free"

[[claim]]
id = "c17"
text = "At the limit a job is refused when no vCPU comes free"
check = "test crates/belljar-hvf/src/spares.rs::at_the_limit_a_job_is_refused_when_no_spare_comes_free"

[[claim]]
id = "c18"
text = "A vCPU that cannot be made is refused and not counted"
check = "test crates/belljar-hvf/src/spares.rs::a_spare_that_cannot_be_made_refuses_and_is_not_counted"

[[claim]]
id = "c19"
text = "A job that panics leaves its vCPU for the next job"
check = "test crates/belljar-hvf/src/spares.rs::a_job_that_panics_leaves_its_spare_for_the_next"
+++
# A world is a reset of a kept platform, and carries nothing over

## Context

A world on a kept platform should start as cheaply as the machine allows ([ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md) sets the gate), and it must not see anything of the world before it. These facts limit the design:

- Hypervisor.framework allows one VM per process, and making a VM and its first vCPU is a large share of a start.
- The image check is carboy's full verification of the image's structure. It depends only on the image's bytes, which do not change while the file is unchanged. Run on every world it would be most of a world's start.
- Mapping and unmapping guest memory and the image in the VM for each world would be the other large share of the start.
- The region (the sentry's block and the pool, [ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)) is mapped read-write into the VM, and the guest can write any page the sentry has mapped. A world can leave data in its heap, its stack, its segments and the sentry's own area.
- On macOS, `madvise(MADV_DONTNEED)` is a hint and does not zero a page: the bytes are read back as written. Linux's meaning does not hold.
- A guest can write any page of its program range, so no watermark of what the sentry placed bounds what a world wrote, and Hypervisor.framework records no guest writes.
- Each `hv_vcpu_create` and `hv_vcpu_destroy` pair grows the process's page tables by about 13 KiB, and nothing gives them back. A world makes a vCPU for every thread and process a program starts ([ADR srkc](2026-12-10-224225-srkc-threads-locks-and-signals.md), [ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md)).
- The host writes code into guest memory. The guest fetches it only after the host cleans its data cache and invalidates its instruction cache, when `CTR_EL0` does not report the caches coherent.
- A world that runs any program makes at least two VM exits, at about 0.7 us a round trip, and sets the vCPU's registers before every run.
- An idle platform must cost nothing: [ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md) says so, and minimal memory is a core expectation.

## Current State

### A world is a reset of a kept VM

- **The Hypervisor.framework adapter keeps its VM and vCPU after a world ends.** The next world loads its memory and resets the vCPU. Worlds that run at the same time each need their own process, as the hypervisor allows one VM per process, and the owner chose one VM for each world.
- **The start is the kept region, cleared and released after each world.** A world's start on the critical path, on a kept VM, with the image checked once and its file kept open, is held to the start gate of [ADR zyq4](2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md). Its floor is the world's two VM exits and its register setup. The clear is off the critical path, except when the next world starts before the previous clear has ended: that world waits for the clear, so no world sees another's memory.

### The image is checked once per image

- A platform checks each image once, and a world maps a checked image without checking it again. The platform keeps the identities of the images it has checked, not a process-wide cache, since the cache belongs to the platform that holds the VM.
- An image's identity is its device, inode, size, modification time and change time, at nanosecond precision. The kernel sets the change time on every write and every metadata change, so damage in place cannot keep an identity. Images are renamed into place, so a new image has a new inode.
- The check and the mapping must be the same file. The check reads the path, and the mapping uses the open file. After the check, the path's identity must equal the open file's. If the path was replaced in between, the world is refused with `ImageDamaged` and the reason "the image was replaced while it was being checked", and nothing is cached for it.
- The cache holds at most 16 identities. When full, it starts again from none.
- carboy's check covers the image's structure, not its content digests. A cached image inherits that gap and does not widen it.

### The image stays mapped between worlds

The platform keeps one image: its identity, its file mapping, its open file and its VM mapping. A world on the same image reuses them. A world on another image unmaps the kept image from the VM, drops its mapping, checks the new image as above and maps it.

### The region is kept, cleared after each world, and released

- The region stays mapped in the VM from the first world until the platform is dropped. The `Mapping` is owned by the platform, not by a world.
- After each world, whether it ended or failed, a background thread clears the region and then releases its pages to the host (`MADV_FREE_REUSABLE`). The clear zeroes the pool blocks the world used and the sentry's block. The sentry records each pool block it hands out in a dirty set in its block, and the host records the blocks it loads. How the sentry's own blocks are zeroed is in [ADR as6z](2026-12-10-184358-as6z-processes-and-programs.md). Released pages are zero when next touched.
- The next world on the platform waits for the clear before it loads anything. So no world reads another's memory, and the reset is exact.
- A clear that fails is an error the caller sees: a typed `Host` error with the call `clear`, and the region is unmapped from the VM before the error is returned. A panic in the clearing thread never reaches the caller.
- An error in a world (a guest fault, a refused call) leaves the platform usable. The next world waits for the clear as always.
- The give-back of [ADR 2qux](2026-12-10-105108-2qux-guest-memory.md) works on the kept mapping: a block given back is unmapped and mapped again in the VM.
- A world's memory is all given back when it ends. Pages are released, not left resident, so an idle platform holds no world's memory.

### A world starts with every register clear, and leaves no register behind

- After `sentry_start`, the sentry's entry clears `x0` to `x30`, `v0` to `v31`, `TPIDR_EL0`, `FPCR` and `FPSR` before its `eret`, as `execve` does. Nothing of the sentry or of an earlier world reaches the program. The sentry clears them in one place because the 11 general registers the host cannot clear come from the sentry's own work before the program starts.
- A thread starts with its parent's SIMD registers, as Linux gives it. The host reads the parent's `q0` to `q31` when the parent asks for a thread (`hvc #5`) and sets them on the new thread's vCPU, with `FPCR` and `FPSR`. `hv_vcpu_set_simd_fp_reg` takes its value in a vector register, which Rust cannot pass to a foreign function, so the call is made in a few lines of assembly (`set_simd`).

### vCPUs are kept

- A thread or a process a program starts runs on a kept vCPU: a host thread that made one vCPU and waits for work. A start takes a waiting one and makes one only when none waits. At its end the vCPU waits again, for this world or the next.
- At most 63 are kept, one for each thread slot but the first, which runs on the platform's own vCPU. They live as long as the platform and are destroyed, each on its own thread, before the VM. A vCPU can be run and destroyed only by the host thread that made it, and a host thread has one vCPU at most.
- At the limit a job waits for a vCPU to come free, or is refused when none does. A vCPU that cannot be made is refused and not counted. A job that panics leaves its vCPU for the next job.
- A world waits for every job it gave a kept vCPU to end before it returns, so a job never outlives the world it borrows.
- The keeping is in `spares.rs` (`Spares`), which knows nothing of a hypervisor: the caller's functions make and unmake what a spare owns, on the spare's thread. It is tested on every system with a fake.
- A thread's start sets all of a kept vCPU's registers.
- Thread starts across worlds grow the process's footprint by under 1 MiB for 3,000 starts in 10 worlds.

### Code the host writes is cleaned

After the host copies the sentry and each of the program's segments into guest memory, it cleans the data cache to the point of unification and invalidates the instruction cache over those bytes, with `sys_icache_invalidate`. The sentry's entry also invalidates every instruction cache once, unless `CTR_EL0.DIC` says fetches see data writes, so no line of an earlier world's code at the same address runs. Two programs in turn at the same addresses each run their own code.

### Rules for host memory the VM maps

These hold for every change to the adapter, such as `fork`:

- Host memory under a mapped range is never replaced. The range is unmapped from the VM, changed, then mapped again, as the give-back does. Replacing host memory in place (`MAP_FIXED`, or `munmap` then a map at the same address) leaves the guest on the old memory.
- A page the host executes is never mapped into the VM: macOS's page-table monitor stops the machine. The guest's code is a copy in anonymous memory, or the image's data. A file that is not an image is refused before mapping.
- A host write of code into guest memory is followed by the clean above.
- A fact of the framework that a design relies on has a test, and is not taken from another project's notes.

### Measurement programs

`measurements/worlds/start.rs` and `measurements/worlds/start_parts.rs` are measurement programs kept in the crate, not product code. `start.rs` has the `--gap-ms` option the measurement uses.

## Consequences

- A world after the first on an image starts without the check. A damaged image is still refused, both when it is first seen and when it is changed later.
- The first world on each image still pays the check.
- Memory of one world cannot be read by the next, by a test that fails without the clear.
- No register carries anything from one world to the next, or from the sentry to the program.
- A platform keeps up to 63 host threads and vCPUs alive between worlds, at about 95 KiB each by another project's figure, not measured here. A long-lived platform's footprint does not grow with thread and process starts.
- A thread's start reads and sets 32 SIMD registers more.
- A world's threads run on host threads the platform owns.
- Worlds that start back to back wait for the previous clear.
- A cache entry holds for the life of its platform. An image changed in a way that keeps its change time (a clock set back by hand, an unusual filesystem) is not checked again.

## Alternatives considered

- **One process and one VM for each world.** Simpler, but each world pays a process start and its first VM. Rejected.
- **Several worlds in one VM,** each in its own address space. The sentry would then be the only boundary between worlds, not the hardware. Rejected by the owner.
- **Track what a world wrote and reset only that.** The program may write its whole range, so no watermark bounds it, and a fault on each first write grows with the pages touched and has no measurement below the clear's cost. Rejected; the clear of the used blocks stays.
- A process-wide image cache: it would share state between platforms.
- A header digest in the image's identity: it reads the file on every world, which is the cost being removed, and the change time already covers every way the bytes can change.
- Checking the image in a background thread: the first world would still wait, and the work is the same.
- No check, trusting the path: a damaged image would reach the sentry.
- One kept mapping per image: it holds many large mappings at once, and a world normally uses one image.
- Discard the kept region with `madvise(MADV_DONTNEED)`: macOS does not zero the pages.
- Keep the region mapped and skip the clear: it leaks one world's memory into the next.
- A fresh region mapped for each world: its VM map and unmap, its page faults and its image open make the start slower than the kept region's.
- Rely on the sentry's zeroing of what it hands out: the program's segments, bss and stack are not handed out by the sentry, so residue would remain.
- Zero only the ranges the sentry knows from its watermarks: the program may write its whole range.
- Resident pages after the clear: they start a world faster but hold the world's memory while the platform is idle. Rejected for idle memory.
- A pool of regions prepared ahead: not measured, and its clear cost multiplies by the pool's size.
- Clear the vCPU's registers from the host before each world: the host cannot clear the registers the sentry sets before the program starts.
- Keep vCPUs within one world only: a platform that runs many worlds with a few threads each would grow its footprint the same way.
- Trim kept vCPUs that wait long: destroying one grows the page tables again when a vCPU is made anew. 63 is the bound.
- Zero a thread's SIMD registers instead of copying the parent's: Linux copies them, and the copy removes the residue as well.
- Invalidate the instruction cache only in the guest: the guest cannot clean a line the host core holds dirty, which the architecture needs when `CTR_EL0.IDC` is 0.
