+++
id = "2qux"
title = "Runtime guest memory as built"
date = 2026-12-10
needs = ["zyq4", "jf7t", "4757"]
amends = ["4757"]
supersedes = []

[[claims]]
id = "c1"
text = "A new anonymous mapping is placed at the top of the arena"
check = "test crates/belljar-linux/src/heap.rs::a_new_mapping_is_zero_even_over_old_bytes"

[[claims]]
id = "c2"
text = "A page handed out again after it was given back reads as zero"
check = "test crates/belljar-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claims]]
id = "c3"
text = "The sentry's memory calls give the answers a Linux program expects"
check = "test crates/belljar-hvf/tests/heap.rs::every_memory_call_gives_the_answer_its_linux_program_expects"

[[claims]]
id = "c4"
text = "A length that overflows when rounded to whole pages is an errno, not a panic"
check = "test crates/belljar-linux/src/heap.rs::a_huge_length_is_an_errno_and_not_a_panic"

[[claims]]
id = "c5"
text = "Random memory calls give arena addresses or errors and never panic"
check = "test crates/belljar-linux/tests/properties.rs::random_memory_calls_give_arena_addresses_or_errnos_and_never_panic"
+++
# ADR 2qux: Runtime guest memory as built

## Context

[ADR 4757](4757-runtime-guest-memory.md) decided the design of runtime guest memory. Building it showed four things the design did not say, and measuring it gave the numbers its gates need.

1. **The arena's blocks must be the host's blocks.** The host gives a block back by unmapping it from the VM, which takes an address and length in the guest's address space. A block counted from an arena base that is only 4 KiB aligned is not a block the host can unmap: the first give-back was refused with a guest fault. Its top end, one MiB below the region's end, was also a partial block, so the last mapped megabytes never counted as a whole block and were never given back.
2. **Mappings placed from the lowest address block the program break.** `brk` grows up from the arena's base. With mappings placed from the lowest free page, a live mapping sat under the break and `brk` refused to grow over it. Linux places mappings from the top of the address space down, for the same reason.
3. **Zeroing a page by bytes is far too slow.** The sentry is built without vector registers, and a byte loop zeroed 56 MiB in about 3.2 ms. ADR 4757 gives a gate of 1 ms for a 64 MiB loop. `dc zva` clears a whole cache block per instruction.
4. **The arena is 58 MiB,** not the 61 MiB of ADR 4757's estimate: the region is 64 MiB, the stack keeps 1 MiB, and the arena's ends are on 2 MiB boundaries. A 64 MiB mapping cannot fit, so the loop gate is measured with 56 MiB.

## Decision

These amend ADR 2qux's decisions. Its other decisions stand.

1. **The arena's bounds are on 2 MiB boundaries** (amends 0010, decision 1). The host writes `heap_base` as the program's loaded end rounded up to 2 MiB, and `heap_limit` as the stack's reserve rounded down to 2 MiB. A partial block at either end is never given back, so the arena holds whole blocks only.

2. **Mappings are placed from the top of the arena, down** (amends 0010, decision 2). `mmap` takes the highest run of free pages, and the hint address is still not used. The program break grows up from the base and meets a mapping only when the arena is nearly full.

3. **Zeroing is a method of the memory port, with `dc zva` in the sentry** (amends 0010, decision 3). `Memory` gains `zero(addr, len)`, whose default writes the bytes. The sentry implements it with `dc zva` over the cache block size read from `DCZID_EL0`, for a range aligned to that block, and writes bytes otherwise. A mapping, `brk` growth, `madvise` and a give-back all zero through this one method. The method is part of the core's memory port, so the platform's answers to it are tested through the same fake memory that the core's tests use.

4. **The give-back check runs only while a block waits.** The sentry asks the arena for a block to give back after each call that returns a value. The arena keeps a flag set when a block became free and clear when none is waiting, so a call that frees nothing costs one flag test, not a scan of the blocks. The flag does not change which block is given back.

5. **The gates of step 4b-1 are measured as follows,** on this Mac (Apple M5 Pro, macOS 27.2), with the ledgerbook batches named:

| Gate (ADR zyq4, step 4 row, and ADR 4757) | Measured | Batch | Result |
|---|---|---|---|
| A freed 2 MiB block is given back, and the footprint falls back to within 1 MiB of the world's start | Footprint added after the give-back: median 573,680 bytes (0.55 MiB; min 557,296, max 590,064), n = 10. A world that allocates nothing adds 327,800 bytes, so the give-back leaves about 0.25 MiB above that floor | `20261210T103849-5908` (5 runs), `20261210T104103-66e8` (5 runs) | Met (at most 1 MiB) |
| A page handed out again reads as zero | The program checks every page of a new mapping after the give-back, before writing; the exit status is the count of non-zero pages | `20261210T103849-5908`, `20261210T104103-66e8` | Met: status 0 in every run |
| A 64 MiB free-and-allocate loop takes at most 1 ms a loop | 56 MiB loop, touching each page, freed each time: (301,962 − 145,410) ticks / 20 = 7,828 ticks a loop, 0.33 ms; scaled to 64 MiB, 0.37 ms | `20261210T103921-e134` (1 loop), `20261210T103923-2030` (21 loops) | Met: 0.37 ms at most 1 ms |
| The walk of `ws-100000` stays at most 20 ms | Median 371,794 ticks = 15.5 ms, n = 10 | `20261210T104053-9636` | Met. An earlier run, `20261210T103939-e75a`, measured 17.6 ms before the flag of decision 4; the flag restored the 15.5 ms of step 4a |
| A 64 MiB image read adds under 1 MiB of footprint (kept from 4a) | 0 bytes added | `20261210T104117-9fdb` | Met |
| The sentry's memory calls answer as Linux programs expect | 20 checks in `heap.c`, run on the hypervisor: 0 failed | `tests/heap.rs` (every call, run in the test) | Met |

6. **Lengths from the program are checked arithmetic** (new, found by a property test). A length near the top of the address space overflowed when rounded up to whole pages, which panicked the sentry, and a panic ends the world with a fault. Rounding now checks for overflow, and an overflowing length is an errno: `ENOMEM` for a mapping and for `mprotect`, `EINVAL` for `munmap`. A property test sends random memory calls with random arguments over 40 seeds; a regression test names the case.

7. **Not measured in this step, and why.**
   - **Eight worlds mapping one 64 MiB image, each adding under 1 MiB.** Worlds on one platform run one at a time, and the footprint is the whole process's. Concurrent worlds need a process each, which is the pool of step 7. It is measured there, not here.
   - **Mapping image files into the guest, with 1000 MiB adding under 2 MiB of footprint.** It needs guest page tables at 4 KiB granularity, which the sentry does not build. ADR 4757, decision 6, moves it to step 4b-1b with its own ADR.

The measurements above were taken before decision 6's change. That change touches only the error paths of the memory calls, not the path a world runs, so the batches stand.

## Consequences

**Positive**
- Every memory gate of step 4b-1 that this Mac can measure is met, with a number and a batch.
- A program that allocates runs in a world, and its freed memory goes back to the host when it stays free for the hold time and the warm reserve is exceeded.
- Zeroing costs 0.33 ms for 56 MiB, so a loop of allocation and free is cheap.

**Negative**
- The arena is 58 MiB, so a world cannot hold a mapping larger than that. A program that needs more fails with `ENOMEM` and does not see wrong memory.
- Under the default reserve of 64 MiB, a world never gives memory back during its run, since its arena is smaller than the reserve. The memory of a world is given back when it ends, as ADR zyq4 says. This is recorded here because it is a consequence of the owner's reserve, not a new decision.

## Alternatives considered

- **Keep the arena's ends as they are, and give back only whole blocks inside them.** A partial block at each end would never count, so up to 2 MiB of the arena would never be given back. Rejected: the 2 MiB boundary costs at most one block and is what the host can give back.
- **Place mappings from the lowest address, and move the break's start.** The break would still meet a mapping as soon as a mapping was placed under it. Rejected: placing from the top is what Linux does, and it keeps the break free.
- **Zero with a byte loop, or with vector registers.** The sentry is built without vector registers, and the byte loop took about 10 times as long as `dc zva` (3.2 ms against 0.33 ms for 56 MiB). Rejected.
