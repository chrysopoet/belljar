+++
id = "p3p8"
title = "Program memory backed on first touch"
date = 2026-12-10
needs = ["4bc4", "4757", "ns8w", "7vpb", "as6z"]
amends = ["4757", "ns8w", "7vpb"]
supersedes = []

[[claims]]
id = "c1"
text = "A program's memory is backed by a pool block only when first touched, and a block is backed once"
check = "test crates/belljar-hvf/src/layout.rs::a_program_block_is_backed_by_the_next_pool_block_once"

[[claims]]
id = "c2"
text = "A touch of an address nothing maps is the program's fault"
check = "test crates/belljar-hvf/tests/heap.rs::a_touch_of_an_address_nothing_maps_is_the_programs_fault"

[[claims]]
id = "c3"
text = "A world maps and touches one gibibyte, backed on first touch"
check = "test crates/belljar-hvf/tests/heap.rs::a_world_maps_and_touches_one_gib_backed_on_first_touch"

[[claims]]
id = "c4"
text = "A block given back reads as zero when it is mapped again"
check = "test crates/belljar-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claims]]
id = "c5"
text = "Mappings are kept as spans, and a mapping needing more spans than the table holds is ENOMEM with nothing changed"
check = "test crates/belljar-linux/src/heap.rs::too_many_spans_is_enomem_and_changes_nothing"

[[claims]]
id = "c6"
text = "madvise DONTNEED gives back whole blocks, zeroes the edges and keeps the mapping"
check = "test crates/belljar-linux/src/heap.rs::madvise_releases_whole_blocks_zeroes_the_edges_and_keeps_the_mapping"

[[claims]]
id = "c7"
text = "A block that nothing maps any more goes back to the memory"
check = "test crates/belljar-linux/src/heap.rs::a_block_nothing_maps_goes_back_to_the_memory"

[[claims]]
id = "c8"
text = "mprotect of unmapped memory is ENOMEM"
check = "test crates/belljar-linux/src/heap.rs::mprotect_checks_the_range_is_mapped"

[[claims]]
id = "c9"
text = "A free block is given back only after its hold and only while more than the warm reserve is free"
check = "test crates/belljar-linux/src/pool.rs::a_free_block_goes_back_after_the_hold_and_only_above_the_reserve"

[[claims]]
id = "c10"
text = "Freeing a block that is not in use gives nothing back"
check = "test crates/belljar-linux/src/pool.rs::a_block_not_in_use_is_never_given_back"

[[claims]]
id = "c11"
text = "A world clears the blocks it used, and the clear zeroes them"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_block_and_the_dirty_pool_blocks"

[[claims]]
id = "c12"
text = "The host reads program memory only through the tables, and refuses an address outside the pool"
check = "test crates/belljar-hvf/src/layout.rs::translation_follows_the_tables_into_the_pool_and_refuses_anything_else"
+++
# ADR p3p8: Program memory backed on first touch

Written after most of its code, not before; it stayed Proposed until it was verified.

## Context

[ADR ddns](../8-process/ddns-what-step-5-and-6-still-need.md) puts a larger region first: `rustc` needs hundreds of MiB, and a world had 62 MiB of program memory at fixed addresses, the same as the guest's physical ones. Each page a program mapped was zeroed when it was handed out, so a reservation cost its whole size (glibc reserves 64 MiB per thread arena with `PROT_NONE`). After each world the host zeroed the whole region.

Facts checked on 2026-12-10, on an Apple M5 Pro with macOS 27.2:

- Hypervisor.framework maps an untouched anonymous mapping of 1, 8 and 32 GiB in 16 us, 41 us and 199 us, once per platform. The default physical address space is 36 bits; 64 vCPUs per VM (a one-off probe, printed by `hv_vm_get_max_vcpu_count` and the map's time).
- Processes, the next steps, need the same virtual addresses backed by different memory, so a program's addresses cannot stay its physical ones.

## Decision

1. **Two parts of guest memory.** The sentry's block (2 MiB at `0x4000_0000`) holds the sentry, its control and result blocks, its page tables and its stack. The **pool** is 2 MiB blocks at physical `0x8_0000_0000`. Both are mapped in the VM once per platform and kept.
2. **The pool's size is the machine's memory, up to 32 GiB** (`hw.memsize`). It is a limit, not a reservation: only touched blocks cost memory. No setting.
3. **The program's address space** (39-bit, its own addresses): loaded segments and the break in `0x4020_0000..0x8000_0000`, as before; mappings in a window from `0x1_0000_0000` to below the stack; an 8 MiB stack ending at `0x70_0000_0000`. The image and the layer keep their addresses.
4. **Backed on first touch.** A translation fault from the program on an address it has mapped (a span, the break, a loaded segment or the stack) takes the lowest free pool block, maps it in the 2 MiB entry, and the instruction runs again. A fault anywhere else ends the run as the program's fault, as before. The sentry's own reads and writes of program memory back the blocks they touch.
5. **Mappings are spans** (`Heap`, up to 512, neighbours merged) rather than a page bitmap. `mmap` costs nothing until touched; a page mapped again over a backed block is zeroed; a block nothing maps any more goes back to the pool; `madvise(DONTNEED)` gives its whole blocks back and zeroes its edges. `mprotect` on unmapped memory is now `ENOMEM`, as on Linux. Protections are still accepted and not enforced ([ADR as6z](../3-interfaces/as6z-step-5b-a-dynamically-linked-program-runs.md)).
6. **The pool (`belljar_linux::Pool`) holds the give-back** of [ADR 4757](4757-runtime-guest-memory.md), decision 4, now by pool block: a block free past the 250 ms hold, while free warm memory is above the 64 MiB reserve, goes back to the host. A block never used is never zeroed or given back: it is still zero.
7. **The clear zeroes what a world used** (amends [ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md), decision 2). The sentry records each pool block it hands out in a dirty set in its block, the host records the blocks it loads, and the clear zeroes those blocks and the sentry's block, then releases them.
8. **The host reads program memory through the tables.** A write to descriptors 1 and 2, `writev`, `getrandom` and the ring find their bytes by walking the tables, which they trust only as far as they point into the pool. The sentry backs those buffers before it forwards the call, and refuses one it cannot with `EFAULT`.
9. **The host's random bytes come from `getentropy`.** Opening `/dev/urandom` cost about 34 us of each start.
10. **The start gate is amended** ([ADR 7vpb](../6-quality/7vpb-the-start-gate-amended-to-the-kept-region-floor.md)): a world's start with the last clear done is the measured value below, not 71 us. A start right after another, which waited for the 62 MiB clear, is now much faster.

### Results

Measured with ledgerbook from belljar's workspace; specs in the organisation's `measurements/belljar/step-5c/`. "Before" is `470c8cc`, built in a worktree, run interleaved with "after".

| Measurement | Before | After | Batch |
|---|---|---|---|
| Start, last clear done (gap 2 ms), median of 101 worlds | 85 us (82–90) | 152 us (128–221) | `20261210T220136-46ca` |
| Start right after another (gap 0) | 2.35 ms (2.26–2.59) | 0.36 ms (0.29–0.40) | same |
| First world of a process (maps region and pool) | 6.7 ms | 6.5 ms | same |
| Peak memory of the 101-world process | 70.9 MiB | 16.2 MiB | same |
| Read of ws-100000 in one world | 432,312 ticks | 445,608 ticks, within the noise; gate 480,000 met | `20261210T215231-2ba7` |
| Touch of 64 / 256 / 1024 MiB, a byte a page | none (62 MiB limit) | 4.7 / 18.5 / 73.8 ms (144 us a block) | `20261210T220119-f91d` |

- The slower quiet start is partly the sentry's start (pool, address space): about 15 to 20 us from its entry to the program, against about 10 us of the program's run, read from the guest counter. The size of the pool is not the cause: a 256 MiB pool starts the same (`belljar-step-5c-start-diagnosis`, batch `20261210T220023-9bf7`), and keeping the sentry's block resident saves only about 25 us (batch `20261210T215623-4ceb`). The rest is not found; it is listed below.
- With the pool, the footprint counts a page the guest touched first when the host first reads it. The remap of ADR 3ybz still removes the host's second charge: 117 MB on reading 56 MiB, 58.8 MB after the remap (`tests/remap.rs`).

### Tests

`belljar-linux`: the pool (`pool.rs`) and the spans (`heap.rs`) as unit tests, the forwarded buffers' `EFAULT` (`tests/answers.rs`). `belljar-hvf`: the tables, the backing and the translation that refuses a forged table (`layout.rs`), the clear by dirty set (`mac.rs`), a world that maps and touches 1 GiB twice, a touch of an unmapped address as the program's fault (`tests/heap.rs`), and every earlier test, the real Debian programs among them (ignored test of `tests/dynamic.rs`, run).

## Consequences

- A world can use up to 32 GiB, and a mapping costs nothing until touched: `rustc`'s reservations fit.
- A world costs, after it ends, the blocks it touched, not a fixed region.
- The quiet start rose from 85 to 152 us (median); a start after another fell from 2.35 to 0.36 ms.
- A program that read memory past its break or outside its mappings now faults, as on Linux; one test program did so and is fixed.
- Processes can now give the same addresses different blocks.

## Alternatives considered

- **Keep addresses equal to physical ones, with a larger region.** Rejected: processes need different blocks at the same addresses, and a reservation would still cost its size.
- **4 KiB pages (level 3 tables).** Rejected for now: 2 MiB blocks are the give-back unit and need no level 3 tables; a sparse program costs up to 2 MiB a touched block. Enforcing protections or copy-on-write may need them later.
- **Zero the whole pool after a world.** Rejected: its cost grows with the pool, not with what a world used.
