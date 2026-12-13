+++
id = "bn2d"
title = "Zeroing runs after the sentry's lock"
date = 2026-12-12
needs = ["p3p8", "srkc", "naan", "x5cd", "me7t", "vf4t"]
amends = ["p3p8", "naan"]
supersedes = []

[[claims]]
id = "c1"
text = "madvise DONTNEED releases a whole block of a range, zeroes the partial edges, and keeps the mapping"
check = "test crates/belljar-linux/src/heap.rs::madvise_releases_whole_blocks_zeroes_the_edges_and_keeps_the_mapping"

[[claims]]
id = "c2"
text = "A block given back reads as zero when it is mapped again"
check = "test crates/belljar-hvf/tests/heap.rs::a_block_given_back_reads_as_zero_when_it_is_mapped_again"

[[claims]]
id = "c3"
text = "A block used before, backed by one thread while another writes into it, loses no write and is zeroed outside the lock"
check = "test crates/belljar-hvf/tests/threads.rs::a_block_used_before_is_zeroed_outside_the_lock_and_no_write_is_lost"

[[claims]]
id = "c4"
text = "A shared copy made over written memory, with a second thread alive, shows the file's bytes and not zeros"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_copy_mapped_over_written_memory_shows_the_file_with_threads"
+++
# ADR bn2d: Zeroing runs after the sentry's lock

## Context

A mapping, the break and `madvise(DONTNEED)` must read as zero ([ADR p3p8](p3p8-program-memory-backed-on-first-touch.md)). The sentry zeroed the backed part of each such range at once, under its lock ([ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)). Only a whole block that a `fork` shares was given back instead ([ADR naan](../3-interfaces/naan-fork-copy-on-write-blocks.md)).

Two new counts, `range_zero_ticks` and `range_zero_bytes` (committed before this change), measured it on carboy's cold build in a world on 2026-12-12. **4.65 GB was zeroed this way in each build, in 2.2–2.4 M ticks, about a third of the 7.1 M ticks the lock was held** (ledgerbook `belljar-step-6v-profile`, batches `20261212T111428-8171` and `20261212T111724-6e6e`). A diagnostic build, thrown away after, split what the calls asked for, before the unbacked parts are skipped. Fresh `mmap` asked for 10.0 GB, fixed `mmap` for 12.3 GB, `madvise` for 0.65 GB and the break for 0.05 GB. A compiler's allocator maps, unmaps and maps over its ranges all the time.

Making the zero lazy, a page at a time on its first touch as Linux does, was weighed and rejected (Alternatives): a fault costs some 20 times the zeroing of the page it backs. The zeroing has to be done. It need not be done under the lock.

## Decision

1. **A whole block in a range to zero is given back,** shared or not. It reads as zero when touched again, and is zeroed then only if it was used before, as any block is backed.
2. **The rest of the range is zeroed after the lock is let go.** Under the lock, the sentry makes the block writable (a copy of a shared one, as before), then keeps the zeroing (the pool block, the offset and the length) in a list of the vCPU that answers the call, and pins the block. When that vCPU lets the lock go, it zeroes each kept range through the physmap, with a barrier, and drops the pin. The call returns to the program only after that.
3. **Only a vCPU that holds the lock keeps a zeroing,** at most 8 at a time. With one thread, the lock is not taken ([ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)), and the zeroing is done at once, as before. So is a ninth in one call.
4. **The sentry zeroes what it kept before it reads or writes the program's memory.** `back_range`, through which every read or write of the program's memory by the sentry goes (`bytes`, `bytes_mut`, a pipe's copy), runs the vCPU's kept zeroings first, under the lock. A file copied into a fresh mapping is then not wiped after it, and nothing reads the old bytes. **Found while building:** without this, carboy's build failed with "corrupt metadata" in an `.rmeta`, because a layer file copied into its mapping was zeroed afterwards. A test on the hypervisor now fails without it.
5. **A pinned block is not freed, shared or copied until its pin goes.** Freeing a block (`free_block`) and sharing it for a `fork` first drop the calling vCPU's own kept zeroings of it, since a freed block is zeroed when it is taken again. Then they wait for the others' pins. The vCPU that holds a pin needs no lock to drop it, so the wait ends. A block made writable for a zeroing is not shared, so it is never the source of a copy-on-write copy while pinned.
6. **The counts name it.** `zero_outside_bytes` counts the bytes zeroed after the lock. `range_zero_ticks` and `range_zero_bytes` count all of this zeroing, under the lock or not.

### Criteria

- The lock's held and waited ticks fall with the spreads apart.
- Most of the bytes a call asks to zero are zeroed after the lock.
- Every build passes. The tests pass, with a test on the hypervisor for decision 1 and one for decision 4 that fails without it.
- The build is no slower (median), and the footprint does not rise beyond the noise.

### Results

Measured with ledgerbook on the machine of [ADR vf4t](vf4t-a-thread-learns-that-no-signal-is-due-without-the-lock.md). The machine was not quiet (load average 4 to 8).

- **The lock, met, with the spreads apart.** `belljar-step-6v-profile`, batch `20261212T112746-e849`, 5 interleaved runs of each counts build, every build's status 0. Held: 4.73 M ticks (4.52–5.21 M) against 7.08 M (6.49–7.97 M), 33 % less. Waited: 12.5 M (9.26–13.4 M) against 19.2 M (18.2–22.5 M), 35 % less.
- **Bytes zeroed after the lock, met.** `belljar-step-6v-outside`, batch `20261212T112822-2cfe`, 3 runs: 3.66–3.68 GB of 3.90–3.92 GB, 94 %. The bytes zeroed in all fell from 4.65 GB to 3.91 GB, the whole blocks that are now given back. The held ticks of that batch, 7.76–10.3 M, came while another session loaded the machine, and are not this ADR's comparison.
- **Faults: 23,030 against 22,983.** The whole blocks given back are backed again by a fault when touched.
- **The build, within the noise.** In the profile's batch: 1,247 ms (1,187–1,357) against 1,257 ms (1,232–1,311). `belljar-step-6v-gate`, batch `20261212T112834-b8ea`, all 30 builds passed: 1,671 ms (1,450–4,365) against 1,743 ms (1,551–5,155) before, and 2,409 ms (1,975–5,880) on the host. The maxima show another load during the batch.
- **Footprint, within the noise.** 913 MiB (853–945) against 920 MiB (824–948).
- **Tests, met.** `heap.c`'s new checks: a fixed mapping over 8 MiB that was written gives at least 6 MiB back to the pool before anything touches it, and reads as zero. The check of the free memory fails before decision 1. `map_shift copy`: with a second thread running, a shared writable mapping of a file (a copy) made over a hole in a written mapping shows the file's bytes. It exits 5 without decision 4. The workspace's tests pass. The opt-in Node test passes. The opt-in userland pack test cannot run on this machine, as before.

### Not verified

- Less time for the build: on this machine and at this load, the lock's 33 % shows in no build time beyond the noise.
- A wait for a pin under real contention. No count records one, and no test makes one happen on purpose.
- Windows and Linux behaviour: as in [ADR vf4t](vf4t-a-thread-learns-that-no-signal-is-due-without-the-lock.md), not on Windows.

## Consequences

**Positive**

- A third of the time the lock was held is now spent by each vCPU on its own, at the same time as the others.
- A range mapped over whole blocks costs nothing until it is touched.

**Negative**

- The sentry has one more rule about the order of things: a kept zeroing is done before any read or write of the program's memory, and a pinned block is never freed or shared. `back_range` and `free_block` are the one place of each.
- A program that writes a range from one thread while another thread's `mmap` of the same range has not returned may see its write zeroed afterwards. Linux makes that `mmap` atomic, so the program would see its write either lost or kept. The race is the program's, within its own memory.
- A whole block given back costs a fault and, if it is touched again, the same zeroing as before.

## Alternatives considered

- **Zero lazily, a page at a time on first touch, through a level 3 table** ([ADR 7mfs](../4-data/7mfs-a-file-mapping-names-the-images-pages-in-4-kib-tables.md)), as Linux does. Rejected: a fault and its take of the lock cost about 20 times the zeroing of a 4 KiB page, so lazy zeroing wins only where fewer than one page in twenty is touched again. An allocator maps a range to use it.
- **Unlock and lock again inside the call to zero.** Rejected: the call's state, borrowed from the sentry under the lock, would have to be given up and taken again in the middle of every memory call.
- **Skip a zeroing when the range is known to be zero already,** such as a range mapped with no access and mapped again. Rejected: protections are not enforced ([ADR as6z](../3-interfaces/as6z-step-5b-a-dynamically-linked-program-runs.md)), so the sentry cannot know that nothing wrote it.
