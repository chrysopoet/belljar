+++
id = "7arf"
title = "A fork's copy is made after the lock"
date = 2026-12-12
needs = ["srkc", "naan", "me7t", "bn2d", "44w6", "46xa"]
amends = ["naan"]
supersedes = []

[[claims]]
id = "c1"
text = "Forty rounds of a fork's block copies, made after the lock with a second thread alive, keep every byte"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_copies_after_the_lock_keep_every_byte"
+++
# ADR 7arf: A fork's copy is made after the lock

## Context

After a `fork`, each block the two spaces share is read-only in both. The first write gets the writer a copy in a block of its own, or the block itself once no other space holds it ([ADR naan](../3-interfaces/naan-fork-copy-on-write-blocks.md)). That 2 MiB copy was made under the sentry's lock ([ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)). After [ADR 46xa](46xa-the-sentry-copies-memory-64-bytes-a-step.md), it was still the largest part of the time the lock was held.

Two new counts, `block_copies` and `block_copy_ticks`, measured it on carboy's cold build in a world on 2026-12-12. About 360 copies took 652 k ticks of the 3.45 M the lock was held, 19 %: 1,810 ticks, or 75 µs, a copy (ledgerbook `belljar-step-6w-blockcopy`, batch `20261212T132018-8e72`, 10 runs: 351–363 copies, 612–867 k ticks). Most of these copies are made at a program's write fault. [ADR 44w6](../4-data/44w6-a-block-backed-at-a-fault-is-zeroed-after-the-lock.md) already zeroes a fault's new block after the lock. A copy can be made the same way, if its source stays unchanged while it is read.

## Decision

1. **A program's write fault on a shared block copies after the lock,** when the vCPU holds the lock (more than one thread is alive). Under the lock, the sentry takes the copy's block and pins the source (the pins of [ADR bn2d](bn2d-the-zeroing-a-call-asks-for-is-done-after-the-lock.md)). It reads the entry, when the source last became free (`Pool::freed_at`), and the world's count of `fork`s. Then it lets the lock go and copies through the physmap (`copy_block`). A write the sentry itself makes (`bytes_mut`, a pipe's copy, a zeroing) still copies under the lock, as before. So does a fault with one thread alive, when there is no lock to take.
2. **The source cannot change while it is copied.** Freeing a block, letting go of a share and sharing it for a `fork` all wait for its pins. So no space lets go of the source during the copy, and no space finds it unshared and writes it. Every space maps it read-only.
3. **The pin goes before the lock is taken again,** because a vCPU that frees the source waits for the pin while it holds the lock.
4. **The copy is named only if nothing changed in between.** With the lock taken again, the copy is named (break before make, as before) and the source let go only if three things hold:
   - the entry still reads as it did, which rules out an unmapping and another thread's copy or take-over;
   - `freed_at` of the source is unchanged, so it was not freed and used again;
   - no `fork` was made. After another thread takes the block over and writes it, only a `fork` makes the entry read as before.

   Otherwise the copy goes back to the pool, and the write runs again. A thread whose process ended meanwhile gives the copy back and ends, as in [ADR 44w6](../4-data/44w6-a-block-backed-at-a-fault-is-zeroed-after-the-lock.md).
5. **The counts name it.** `block_copies` and `block_copy_ticks` count every such copy and its ticks, under the lock or not. `block_copies_outside` counts those made after the lock, and `block_copies_dropped` those that went back.
6. **The zeroings a vCPU keeps for after the lock take a word each** (block, offset and length in 14, 21 and 22 bits), not three. With this change, the counts build's statics passed the end of the sentry's block (`sentry.ld`'s check) by 640 bytes. The packing gives back 2 KiB: 3,168 bytes are left in a normal build and about 2,900 in a counts build.

### Criteria

- The ticks spent in faults fall, with the spreads apart.
- The lock's held ticks fall (median), in two batches.
- Most block copies in carboy's build are made after the lock, and few go back.
- Every build passes, the pool's peak does not rise beyond the noise, and the build is no slower (median).
- A test on the hypervisor, with a second thread alive, forks 40 times. Each time the child's two threads write the same four shared blocks at once while the parent writes them too, and both sides check every byte. It fails when the copy after the lock is skipped, and a counts build shows the copies outside the lock.

### Results

Measured with ledgerbook on the machine of [ADR 46xa](46xa-the-sentry-copies-memory-64-bytes-a-step.md), in belljar's workspace. `head` is belljar's last commit (ADR 46xa) and `work` this change, each a counts build. Every build's status was 0.

- **Faults, met, with the spreads apart.** `belljar-step-6w-profile`, batch `20261212T132832-642d`, 10 interleaved runs a cell: 599 k ticks (570–614 k) against 1.07 M (1.05–1.13 M), −44 %. Batch `20261212T132956-dfe8`: 598 k (586–610 k) against 1.09 M (1.07–1.13 M), −45 %.
- **The lock's held ticks, met for the median; the spreads overlap by a run.** First batch: 2.83 M (2.75–5.03 M) against 3.17 M (3.13–4.82 M), −11 %. Second batch: 2.78 M (2.74–3.33 M) against 3.22 M (3.12–3.54 M), −14 %. The waits fell from 7.9–8.0 M to 5.6–6.1 M (medians), within the noise.
- **Copies after the lock, met.** `belljar-step-6w-blockcopy`, batch `20261212T132906-0db3`, 10 runs: 429 (415–435) of 481 (462–489) copies were made after the lock, and 17 (14–25) went back.
- **More copies than before.** 481 against about 360 (batch `20261212T132018-8e72`), and 936 k copy ticks against 652 k. Before, a second space that wrote the block waited for the lock while the first copied, then often found it unshared and took it over. Now both copy at the same time, each on its own vCPU and outside the lock. The extra copies show neither in the pool's peak, 506 against 503 and 506 against 505 blocks (within the noise), nor in the build.
- **The build, within the noise.** In the profile's batches: 1,053 ms (1,045–1,139) against 1,059 ms (1,050–1,146), and 1,055 ms against 1,064 ms. The gate, `belljar-step-6w-gate`, batch `20261212T133040-f519`, all 30 builds passed: 1,070 ms (1,058–1,099) against 1,074 ms (1,064–1,107) before, within the noise, and 1,463 ms (1,435–1,527) on the host.
- **Tests, met.** `tests/copies.rs`'s new test passes in a normal and in a counts build, where it checks at least 320 copies outside the lock and fewer drops than copies. With the copy after the lock skipped, the child finds a wrong byte (exit 6). `Pool::freed_at` has a unit test: it moves when the last holder lets go, and not when one of two does. The workspace's tests pass.

### Not verified

- A copy that goes back because a `fork` or a free happened in between. The drops counted in carboy's build show that it happens; no test forces each of the three reasons on purpose.
- That `freed_at` cannot repeat a value. It is the counter tick of the last free, and the pool does not clear it between worlds. A block in use carries the tick of its last free, from this world or an earlier one, and a later free writes a later tick. Equality across worlds would need the virtual counter to go back. That is not checked.
- Windows and Linux behaviour: as in [ADR 46xa](46xa-the-sentry-copies-memory-64-bytes-a-step.md), the sentry runs only on Hypervisor.framework. `crosscheck` builds and lints the change for Linux and Windows and runs their tests.

## Consequences

**Positive**

- A fork's copies, the largest part of what the lock held after ADR 46xa, are made by each vCPU on its own, at the same time as the others.
- A program's write after a `fork` waits for the lock twice for a short time, not once for a 2 MiB copy.

**Negative**

- Two spaces that write one shared block at once now both copy it, where one used to take it over: more copies, and more memory traffic.
- The fault path has one more rule of order: a pin is dropped before the lock is taken again, and the copy is checked before it is named. `writable_fault` and `finish_copy` are the one place of each.
- The sentry's block is nearly full: about 3 KiB of room for the statics after code grows. A change that adds code or statics will need room, which this ADR does not give for the long term.

## Alternatives considered

- **Keep the pin until the lock is taken again.** Rejected: a vCPU that frees the source, letting go of it or ending its process, waits for the pin while it holds the lock, and the copier waits for the lock. The two would deadlock.
- **A count of lets-go per block, checked in place of `freed_at` and the `fork`s.** Rejected: 16,384 blocks need 32 KiB of statics, more than the sentry's block has left. A count per block number modulo 256 (512 bytes) still left the counts build 640 bytes over.
- **Copy after the lock for the sentry's own writes too.** Rejected for now: those writes come inside a call that holds the sentry's state under the lock, and letting the lock go in the middle of a call is what [ADR bn2d](bn2d-the-zeroing-a-call-asks-for-is-done-after-the-lock.md) rejected.
- **Make room by moving the table of processes (381 KiB) out of the sentry's block.** Not this ADR: it changes [ADR 2f5m](../3-interfaces/2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md)'s decision, and a world's start would back and zero a block for it. It is a next step, with the start time measured.
