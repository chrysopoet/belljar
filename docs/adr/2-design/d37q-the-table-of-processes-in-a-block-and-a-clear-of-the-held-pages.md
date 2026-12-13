+++
id = "d37q"
title = "The table of processes moves to a block"
date = 2026-12-12
needs = ["ns8w", "p3p8", "2f5m", "gccq", "7arf"]
amends = ["ns8w", "p3p8", "2f5m"]
supersedes = []

[[claims]]
id = "c1"
text = "A table of zeroes holds only free entries, so each new world starts from a free table"
check = "test crates/belljar-linux/tests/limits.rs::a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another"

[[claims]]
id = "c2"
text = "The clear zeroes the sentry's block and each pool block the world used, and leaves a pool block it did not use"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_block_and_the_dirty_pool_blocks"

[[claims]]
id = "c3"
text = "A clear zeroes every held page of a range and brings in no other page"
check = "test crates/belljar-hvf/src/mac.rs::a_clear_zeroes_the_held_pages_and_faults_in_no_other"

[[claims]]
id = "c4"
text = "A world leaves no memory for the next one, which finds none of the writer's markers"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_world_leaves_no_memory_for_the_next_one"
+++
# ADR d37q: The table of processes moves to a block

## Context

The sentry's code and statics share the first 1 MiB of its block, up to the control block at `0x4010_0000`, and `sentry.ld` checks that they end below it. After [ADR 7arf](7arf-a-forks-block-copy-is-made-after-the-lock.md), 3,168 bytes were left in a normal build and about 2,900 in a counts build. ADR 7arf itself first went 640 bytes over in a counts build. Any change that adds code or statics will stop the build again.

The largest static is the table of processes, 390,184 bytes (`PROCESSES`, from the map of 2026-12-12). [ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md) put it in `.bss`, which the host zeroes after each world. The table is all zeroes when free (`Processes::NEW`). The spaces' records and inotify's area already live in blocks of the sentry's area, which only EL1 reaches ([ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md), [ADR gccq](../3-interfaces/gccq-inotify-from-the-worlds-own-changes.md)).

The first build of this ADR moved the table into such a block and nothing more. A world's start, back to back, went from 378 µs to 459 µs, +21 %, spreads apart (ledgerbook `belljar-step-6w-start`, batch `20261212T133849-31c9`). The block is one more dirty pool block. After each world the host's clear writes zeroes over every dirty block, all 2 MiB of it, then releases its pages ([ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md), [ADR p3p8](p3p8-program-memory-backed-on-first-touch.md)). The world touched 390 KB of the block. The other 1.6 MB had been released after the last world, and the zeroes faulted each of those pages in again.

A second build zeroed every dirty block and the sentry's block only in the pages `mincore` marks as holding bytes. The start fell to 302 µs (296–314) against 371 µs (352–382), −19 %, spreads apart (batch `20261212T134048-5b1b`). But carboy's build got slower: 1,094 ms against 1,063 ms, 20 runs each (`belljar-step-6w-clear`, batch `20261212T134423-859a`). In the same batch, the table moved with the old clear of whole blocks was as fast as head: 1,063 ms against 1,063 ms. So the cost is in the clear by `mincore`, not in the table's block. The program's blocks in a build are mostly written, so asking first costs more than writing them whole. A one-off timing on the host pointed the same way; it was not recorded, and this ADR does not rest on it. The sentry's own blocks (a thread's stack, the pipes, the records, inotify's area, the table) are mostly untouched.

## Decision

1. **The table of processes is a block of the sentry's area** (`PROCESSES_VA`, after inotify's), which only EL1 reaches. `sentry_start` backs it before it makes the sentry. A pool block the world has not used is zeroes, which is `Processes::NEW`, and `Sentry::new` writes PID 1's entry alone, as before. A const assertion keeps the table in the block and the block in the area's level 1 entry. The static is gone.
2. **The sentry names the blocks it backs for its own memory,** in a sparse set of one bit a pool block, after the dirty set (`SPARSE`, `0x4010_1800`). `back_as` with the stacks' attributes sets the bit: a thread's stack, the pipes, the records, inotify's area and the table.
3. **The clear zeroes the sentry's block and each sparse block only in the host pages that may hold bytes.** The host asks `mincore` which 16 KiB pages are in memory or paged out to the compressor, zeroes those, then releases the range as before (`zero_held`). Every other dirty block is written whole, as before. Any page of an anonymous mapping that is in neither state is the zero page at its next touch, so the guarantee of [ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md) is unchanged: no world sees another's memory. The bit only chooses the faster way; either way leaves the block zero, so a bit left on a block the program later uses costs speed, not safety. The sparse set lies in the sentry's block, which the clear zeroes, so each world starts with it empty. A failed `mincore` is the clear's failure, a `Host` error with the call `mincore`.

### Criteria

- The sentry's statics have room again: more than 64 KiB below the control block, in both builds.
- A world's start, back to back, is no slower than before (median), and its first start too.
- The footprint a world adds does not rise.
- Every build passes, and carboy's build in a world is no slower (median).
- The tests pass, the residue tests among them, with a unit test that the clear zeroes every page that was written and faults in none that was not.

### Results

Measured with ledgerbook on the machine of [ADR 7arf](7arf-a-forks-block-copy-is-made-after-the-lock.md), in belljar's workspace. `head` is belljar's last commit (ADR 7arf) and `work` this change, release builds.

- **Room, met.** The statics end at `0x4009_FE90` in a normal build and `0x4009_FFA8` in a counts build (`sentry.map`): about 384 KiB of room in each, from 3,168 and about 2,900 bytes.
- **The start back to back, not met for the median; the spreads overlap.** `belljar-step-6w-start`, 10 interleaved runs of 101 worlds each: 381 µs (360–421) against 346 µs (315–379), batch `20261212T134831-9c32`; 384 µs (367–466) against 351 µs (334–435), batch `20261212T135205-0153`. That is +33 to +35 µs, about +10 %, in each batch. The first start is within the noise: 5.46 against 5.57 ms, and 5.42 against 5.50 ms.
- **Where the start's time goes.** `belljar-step-6w-start-split`, batch `20261212T135316-f8c2`, the same 10 runs with two variants built by hand: this change 382 µs (369–398), head 355 µs (342–372); with the sentry's block written whole, as head does, 392 µs (384–395); with every dirty block cleared by `mincore`, the second build above, 302 µs (295–322). A small world's program blocks are mostly untouched, so they gain from asking `mincore`, and a build's lose. This ADR takes the build: the start's cost is about 30 µs a world, the build's was 31 ms. Choosing the way per block without asking `mincore` needs to know how much of a block the program touched, which the sentry does not see. It is a next step.
- **Footprint, met.** `belljar-step-6w-footprint`, batch `20261212T135404-e071`, 10 runs each: the footprint a world adds is 0 bytes for both; the host's peak, 207.9 MiB (207.8–207.9) against 209.2 MiB (209.1–209.2), spreads apart.
- **The build, met.** `belljar-step-6w-gate`, batch `20261212T134838-6740`, all 30 builds passed: 1,062 ms (1,046–1,133) against 1,058 ms (1,048–1,097) before, within the noise, and 1,463 ms (1,438–1,520) on the host. `belljar-step-6w-clear`, batch `20261212T134927-1bd9`, 20 runs a cell: 1,059 ms (1,039–1,225) against 1,057 ms (1,038–1,086), within the noise; the host's peak, 2,011 MiB (1,975–2,054) against 2,091 MiB (2,061–2,151), −80 MiB, spreads apart, because the stacks' blocks are no longer faulted in to be zeroed.
- **Tests, met.** `clear_tests`' new test writes 5 pages of 256 and checks that every byte reads zero after `zero_held`. It also checks that zeroing a fresh mapping leaves none of its pages in memory. The clear's test marks one of its dirty blocks sparse, so both ways run, and checks that every byte of both is zero. The workspace's tests pass, the residue and fork tests among them.

### Not verified

- `mincore`'s marks for a page the kernel has compressed: the test does not force memory pressure. The rule zeroes a page marked paged out, which brings it back in. A page whose marks the kernel did not set while it held bytes would not be zeroed. That would be the kernel's report being wrong.
- Windows and Linux behaviour: the clear is in the Hypervisor.framework adapter, and the sentry runs only there. `crosscheck` builds and lints for Linux and Windows and runs their tests.

## Consequences

**Positive**

- The sentry's code and statics have about 384 KiB to grow into.
- The clear no longer faults in the untouched pages of the sentry's own blocks to zero them: the host's peak in carboy's build is 80 MiB lower.

**Negative**

- A world backs one more pool block from its start, of which it touches about 390 KB. A small world's start back to back is about 30 µs slower (+10 %, median, the spreads overlapping), against [ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md)'s table in `.bss`.
- For the sentry's blocks the clear depends on `mincore`'s report of residency. A wrong report would leave bytes for the next world, where the old clear wrote every byte.

## Alternatives considered

- **Keep the table in `.bss` and make room elsewhere.** Rejected: the next largest statics are the read set's (192 KiB, carboy's sizes) and the pool (152 KiB). Shrinking either changes what a world can hold.
- **Move the table and keep the clear of whole blocks.** Rejected: +81 µs a start (above).
- **Clear every dirty block by `mincore`.** Rejected: the start is 19 % faster, but carboy's build is 31 ms slower (above).
- **Choose by the number of dirty blocks,** `mincore` for a small world. Rejected: a threshold is a setting with no measurement behind it, and a small world can still write whole blocks.
- **Skip the clear of the table's block,** since `Sentry::new` marks every entry free. Rejected: the block would carry the last world's records into the next, against [ADR ns8w](../4-data/ns8w-kept-region-start-and-the-corrected-clear-cost.md)'s guarantee, even if only EL1 reads them.
- **Release each dirty block with no zeroing, and rely on the release.** Rejected: `MADV_FREE_REUSABLE` lets the kernel keep a page's bytes until it reclaims it. Only a page that was written and then zeroed is known to read zero.
