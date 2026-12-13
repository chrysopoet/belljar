+++
id = "9up4"
title = "A clean start and kept vCPUs"
date = 2026-12-11
needs = ["tz8q", "ns8w", "p3p8", "srkc", "72jc", "pae9"]
amends = ["tz8q", "srkc", "pae9"]
supersedes = []

[[claims]]
id = "c1"
text = "A program starts with every register clear"
check = "test crates/belljar-hvf/tests/start.rs::a_program_starts_with_every_register_clear"

[[claims]]
id = "c2"
text = "A world after one that filled its registers starts clear, and so does a thread on a kept vCPU"
check = "test crates/belljar-hvf/tests/start.rs::a_world_after_one_that_filled_its_registers_starts_clear"

[[claims]]
id = "c3"
text = "A thread starts with its parent's SIMD registers"
check = "test crates/belljar-hvf/tests/start.rs::a_thread_starts_with_its_parents_simd_registers"

[[claims]]
id = "c4"
text = "Two programs in turn at the same addresses each run their own code"
check = "test crates/belljar-hvf/tests/start.rs::programs_in_turn_at_the_same_addresses_each_run_their_own_code"

[[claims]]
id = "c5"
text = "Jobs in turn reuse one kept vCPU"
check = "test crates/belljar-hvf/src/spares.rs::jobs_in_turn_reuse_one_spare"

[[claims]]
id = "c6"
text = "Jobs at once each get a vCPU, up to the limit"
check = "test crates/belljar-hvf/src/spares.rs::jobs_at_once_make_a_spare_each_up_to_the_limit"

[[claims]]
id = "c7"
text = "At the limit a job waits for a vCPU to come free"
check = "test crates/belljar-hvf/src/spares.rs::at_the_limit_a_job_waits_for_a_spare_to_come_free"

[[claims]]
id = "c8"
text = "At the limit a job is refused when no vCPU comes free"
check = "test crates/belljar-hvf/src/spares.rs::at_the_limit_a_job_is_refused_when_no_spare_comes_free"

[[claims]]
id = "c9"
text = "A vCPU that cannot be made is refused and not counted"
check = "test crates/belljar-hvf/src/spares.rs::a_spare_that_cannot_be_made_refuses_and_is_not_counted"

[[claims]]
id = "c10"
text = "A job that panics leaves its vCPU for the next job"
check = "test crates/belljar-hvf/src/spares.rs::a_job_that_panics_leaves_its_spare_for_the_next"
+++
# ADR 9up4: A clean start and kept vCPUs

## Context

Another project runs a Linux system-call layer, a fork of gVisor, inside a Hypervisor.framework machine on Apple silicon, as belljar does. It publishes design notes on what the framework does, with probes behind them. They were read on 2026-12-11 for what belljar can use: faults it may share, costs it may avoid, and tests it lacks. Only facts were taken; no code was read for copying. Each fact belljar relies on below was checked here, by a test or a measurement, since the other project's notes say an observation is not a contract.

Measured with ledgerbook, specs in `measurements/belljar/step-5h/` of the organisation repository, Apple M5 Pro, macOS 27.2, release builds, 10 runs per cell. "Before" is `83a645c`.

| Fact reported by the other project | Checked here | Result |
|---|---|---|
| Each `hv_vcpu_create` and `hv_vcpu_destroy` pair grows the process's page tables by about 13 KiB, to about 32 MiB, and nothing gives them back | belljar makes and destroys a vCPU for every thread and every process a program starts ([ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md), [ADR pae9](../3-interfaces/pae9-processes-vfork-wait4-and-an-address-space-each.md)). `starts.toml`, batch `20261211T012150-2bb2`: 10,000 thread starts in 10 worlds, after a first of 1,000 | **Holds.** The footprint grew by 19.5 MiB (19.1 to 19.8) over the 10,000; the peak footprint of the process was 34.4 MiB. `growth.toml`, batch `20261211T013251-f263`, a new process per run: 1.15 MB over 100 starts and 11.6 MB over 1,000, about 11.5 KiB a start, then 19.7 MB over 10,000 after a first 1,000, where it levels off |
| Advice that frees memory (`MADV_FREE_REUSABLE`) frees nothing while the VM maps the range | The clear after a world zeroes the blocks the world used from the host, then gives that advice while the VM maps them ([ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md), [ADR p3p8](p3p8-program-memory-backed-on-first-touch.md)). `release.toml`, batch `20261211T012509-e4bb` | **Does not hold for the clear.** A world that touched 256 MiB left 0.36 MiB (0.34 to 0.38) once its clear ended, and one of 1 GiB 1.16 MiB (1.15 to 1.18). The pages the guest only touched are the ones the host's zeroing then wrote, and they are freed |
| The host's write after `hv_vm_map`, to memory nothing touched yet, is seen by the guest, in every order | The host writes the sentry, the control block, the tables, the program and its stack into fresh and cleared memory for every world | **Holds.** Every world depends on it; `tests/hypervisor.rs` `a_world_leaves_no_memory_for_the_next_one` checks a block reused after a clear reads as zero |
| Replacing the host memory under a mapped range (`MAP_FIXED`, or `munmap` then a map at the same address) leaves the guest on the old memory; unmapping first, then mapping again, is safe | `give_back` and a layer's spill unmap from the VM, change the host memory, then map again | **The safe order is used everywhere.** No code replaces host memory under a mapped range |
| Code the host writes is fetched by the guest only after the host cleans its data cache and invalidates the instruction cache | The host loads the program's segments and the sentry; the sentry cleans only code it writes itself ([ADR 72jc](../3-interfaces/72jc-execve-the-sentry-loads-a-program.md)) | **Not done by the host before this ADR.** No wrong fetch was seen: 500 pairs of worlds alternating two programs at the same addresses each ran their own code. The architecture requires the clean when `CTR_EL0` does not report the caches coherent, so it is a rule, not a fault seen |
| A page the host executes must never be mapped into the VM: macOS's page-table monitor stops the machine | belljar maps anonymous memory and the image, a data file opened read-only and checked before it is mapped | **Holds by construction.** A file that is not an image is refused before mapping (`tests/hypervisor.rs`). Not tested further: a test would stop the machine |
| A vCPU can be run and destroyed only by the host thread that made it; one host thread has one vCPU at most | Kept vCPUs (below) are kept with their threads | Followed |

The study also showed three defects of belljar's own, by a program written for it (`regs_at_start`, in the testkit), on `83a645c`:

- **A world inherits the last world's SIMD registers, `TPIDR_EL0` and `FPCR`** on the same platform. The platform's vCPU runs every world, and the host set only `x0` to `x30` before each. A world that filled `v0` to `v31` left all 32 for the next. That breaks [ADR tz8q](../4-data/tz8q-kept-region-and-image-between-worlds.md)'s rule that a world leaves nothing for the next.
- **A program the host starts sees the sentry's values in 11 general registers** (the mask `0x40003c77`), where `execve` starts one with every register clear ([ADR 72jc](../3-interfaces/72jc-execve-the-sentry-loads-a-program.md)).
- **A thread starts with zeroed SIMD registers.** On Linux, `clone` gives the child a copy of its parent's.

## Decision

1. **A program starts with every register clear.** After `sentry_start`, the sentry's entry clears `x0` to `x30`, `v0` to `v31`, `TPIDR_EL0`, `FPCR` and `FPSR` before its `eret`, as `exec_start` does for `execve`. Nothing of the sentry or of an earlier world reaches the program. This amends [ADR tz8q](../4-data/tz8q-kept-region-and-image-between-worlds.md), decision 7, to cover the vCPU's registers too.
2. **A thread starts with its parent's SIMD registers.** The host reads the parent's `q0` to `q31` when the parent asks for a thread (`hvc #5`), and sets them on the new thread's vCPU, with `FPCR` and `FPSR` as before. This amends [ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md). `hv_vcpu_set_simd_fp_reg` takes its value in a vector register, which Rust cannot pass to a foreign function yet, so the call is made in a few lines of assembly (`set_simd`).
3. **vCPUs are kept.** A thread or a process a program starts runs on a kept vCPU: a host thread that made one vCPU and waits for work. A thread's start takes a waiting one and makes one only when none waits; at its end the vCPU waits again, for this world or the next. At most 63 are kept, one for each thread slot but the first, which runs on the platform's own vCPU. They live as long as the platform and are destroyed, each on its own thread, before the VM. This amends [ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md), which made a vCPU for each thread on a host thread of the world's scope, and [ADR pae9](../3-interfaces/pae9-processes-vfork-wait4-and-an-address-space-each.md), whose processes start the same way.
   - The keeping is in `spares.rs` (`Spares`), which knows nothing of a hypervisor: what a spare owns is made and unmade by the caller's functions on the spare's thread. It is tested on every system with a fake.
   - A world waits for every job it gave a kept vCPU to end before it returns, so a job never outlives the world it borrows.
   - A kept vCPU's registers are all set at a thread's start (decision 2 and [ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)). A stop sent to a vCPU at the end of a world that it has already left makes its next run return at once, and the run loop already runs again after a stop.
4. **The host cleans the code it writes.** After it copies the sentry and each of the program's segments into guest memory, the host cleans the data cache to the point of unification and invalidates the instruction cache over the bytes, with `sys_icache_invalidate`. The sentry's entry also invalidates every instruction cache once, unless `CTR_EL0.DIC` says fetches see data writes, so no line of an earlier world's code at the same address runs.
5. **Rules for host memory the VM maps,** for every later change, such as `fork` and clone:
   - Host memory under a mapped range is never replaced. The range is unmapped from the VM, changed, then mapped again, as `give_back` does.
   - A page the host executes is never mapped into the VM. Code the guest runs is a copy in anonymous memory, or the image's data.
   - A host write of code into guest memory is followed by the clean of decision 4.
   - A fact of the framework that a design relies on gets a test, and is not taken from another project's notes.

### Results

| What | Spec, batch | Before median, range | After median, range | Verdict |
|---|---|---|---|---|
| Footprint growth over 10,000 thread starts in 10 worlds | `starts.toml`, `20261211T012150-2bb2` | 19,534,696 bytes (19,116,880 to 19,772,744) | −565,212 bytes (−704,512 to −491,448) | No growth; 19.5 MiB less |
| Peak footprint of that process | the same | 34.4 MiB (34.3 to 34.5) | 4.5 MiB (4.4 to 5.2) | 7.6× less |
| Host time per thread start and join, across worlds | the same | 30,331 ns (29,901 to 31,540) | 9,176 ns (8,654 to 10,140) | 3.3× faster |
| 1,000 thread starts and joins in one world, as the guest counts them | `threads.toml`, `20261211T012329-e836` | 859,955 ticks (831,890 to 1,050,219) | 211,517 ticks (202,160 to 238,513) | 4.1× faster: 8.8 us a start and join, from 35.8 us |
| 200 rounds of `vfork`, `execve` and `wait4` | `spawn.toml`, `20261211T012335-3333` | 481,881 ticks (458,125 to 539,201) | 331,474 ticks (306,385 to 402,867) | 1.45× faster: 69 us a round, from 100 us |
| A world's start, waiting for the last clear (gap 0) | `start.toml`, `20261211T012339-bcba` | 466,729 ns (376,791 to 553,750) | 466,542 ns (428,542 to 560,625) | Within the noise |
| A world's start after its clear has ended (gap 2 ms) | the same | 278,167 ns (225,042 to 286,791) | 285,375 ns (260,875 to 326,083) | Within the noise |
| The whole read of ws-100000, debug ([ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)'s gate of 480,000) | `walk.toml`, `20261211T012357-4fc8` and `20261211T012426-8beb` | 544,805 and 510,224 ticks | 551,801 and 490,232 ticks | Within the noise in both sittings. The gate is missed by both builds while other work loaded the machine (load average 4 to 5); see below |

### Tests

- `belljar-hvf/tests/start.rs`, on the hypervisor: a program starts with every register clear; a world after one that filled its registers starts clear, and so does a thread on a kept vCPU; a thread starts with its parent's 32 SIMD registers; two programs in turn at the same addresses, 50 times, each run their own code. The first three fail on `83a645c`.
- `belljar-hvf/tests/kept.rs`, its own process: 3,000 thread starts across 10 worlds grow the footprint by under 1 MiB. On `83a645c` they grew it by 21.5 MiB, and the test fails.
- `belljar-hvf/src/spares.rs`, on every system, with a fake vCPU: jobs in turn reuse one spare; jobs at once make one each, up to the limit; at the limit a job waits for one to come free, or is refused when none does; a spare that cannot be made is refused and not counted; a job that panics leaves its spare for the next; dropping unmakes each.
- The tests of threads, processes and pipes on the hypervisor passed 15 times in a row with kept vCPUs.

### Found while working, not done here

- The debug walk is over its gate in this sitting for `83a645c` too, so the miss is not this change's: [ADR pae9](../3-interfaces/pae9-processes-vfork-wait4-and-an-address-space-each.md) measured 473,073 on a quiet machine. Its spread rises with the machine's load. A sitting on a quiet machine, before the next change to the call path, decides whether the gate still holds.

### Left to later ADRs, in the order of ADR bssm

What else the study gives is for the work it serves, and is not built here:

- **Conformance:** gVisor's system-call tests, built as aarch64 Linux programs and run by the organisation's conformance runner with Linux in a container as the reference. Most of them call `fork`, so they serve best after `fork`. How the programs are built and packed is a decision of its own.
- **Signals, `poll` and `epoll`, `/proc`:** Linux's behaviour is checked against gVisor's sentry (Apache-2.0) as a reference that is read, not translated: its arm64 signal frame, `clone` flags, `wait4`, pipes, `epoll` and the files of `/proc`.
- **The vDSO for the clocks:** the guest's counter against the host's, and the offset of the guest's virtual timer, are measured then.
- **Clone:** the costs of a stage-2 fault, of a map and an unmap, and of sharing host memory between two machines, measured by belljar's own probes before the design.

## Consequences

- No register carries anything from one world to the next, or from the sentry to the program.
- Thread and process starts cost a quarter and two thirds of what they did, and a long-lived platform's footprint no longer grows with them. A platform keeps up to 63 host threads and vCPUs alive between worlds: about 95 KiB each, by the other project's figure, which was not measured here.
- A thread's start reads and sets 32 SIMD registers more; the start is still 4.1 times faster.
- The `std::thread::scope` of a world is gone; a world's threads run on host threads the platform owns.

## Alternatives considered

- **Clear the vCPU's registers from the host before each world.** Rejected: the 11 general registers come from the sentry's own work before the program starts, which the host cannot clear; the sentry clears them all in one place, as `execve` does.
- **Keep vCPUs within one world only.** Rejected: each world would make its vCPUs again, and a platform that runs many worlds, each with a few threads, would grow its footprint to the same 33 MiB.
- **Trim kept vCPUs that wait long.** Rejected: destroying one grows the page tables again when it is made anew; 63 is the bound.
- **Zero a thread's SIMD registers instead of copying the parent's.** Rejected: Linux copies them, and the copy removes the residue as well.
- **Invalidate only in the guest.** Rejected: the guest's invalidation cannot clean a line the host core holds dirty, which the architecture needs when `CTR_EL0.IDC` is 0.
- **Unmap the pool before the clear's advice.** Not needed: the clear gives the memory back as it is (Context).
