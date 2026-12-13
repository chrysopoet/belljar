+++
id = "44w6"
title = "A used block is zeroed after the lock"
date = 2026-12-12
needs = ["p3p8", "srkc", "x5cd", "bn2d"]
amends = ["x5cd"]
supersedes = []

[[claims]]
id = "c1"
text = "A block used before, backed by one thread while another writes into it, loses no write and is zeroed outside the lock"
check = "test crates/belljar-hvf/tests/threads.rs::a_block_used_before_is_zeroed_outside_the_lock_and_no_write_is_lost"

[[claims]]
id = "c2"
text = "A write into a block that another thread is backing is kept, with no write lost across many rounds"
check = "test crates/belljar-hvf/tests/threads.rs::a_write_into_a_block_another_thread_is_backing_is_kept"

[[claims]]
id = "c3"
text = "Threads that fault on one fresh slot at once each see the file's bytes and keep their own write"
check = "test crates/belljar-hvf/tests/map_shift.rs::threads_fault_on_the_same_slot_at_once"
+++
# ADR 44w6: A used block is zeroed after the lock

## Context

A program's first touch of a 2 MiB slot is a fault, and the sentry backs the slot with a pool block ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)). A block used before is zeroed through the physmap before the entry names it, so no other thread can write it before the zeroing ([ADR x5cd](x5cd-a-block-used-before-is-zeroed-before-its-entry-names-it.md)). That zeroing was done under the sentry's lock.

After [ADR bn2d](../2-design/bn2d-the-zeroing-a-call-asks-for-is-done-after-the-lock.md) moved a call's zeroing out of the lock, the faults' zeroing was the next part of the time held. Carboy's cold build zeroes about 1,130 blocks this way, 2.25 GB, which took 0.86–1.76 M ticks of the 4.7–6.9 M held (ledgerbook `belljar-step-6v-profile`, batches `20261212T112746-e849` and `20261212T113913-0972`, cell `head`). Until its entry names it, the block is the faulting vCPU's alone. Nothing needs the lock while it is zeroed.

## Decision

1. **A fault that needs a block used before takes it under the lock, and zeroes it after.** `back_fault` takes the block and marks it used, then gives it back to `sentry_abort` without naming it. The vCPU lets the lock go, zeroes the block through the physmap, and takes the lock again (`finish_fault`).
2. **With the lock again, the fault is checked once more.** If the thread's process ended meanwhile, the block goes back and the thread ends, as at the start of a fault. If the address is no longer mapped, the block goes back and the fault is the program's, as any fault on an unmapped address. If another thread backed the slot meanwhile, the block goes back and the fault is answered by what is there. Otherwise the entry names the block. ADR x5cd's rule stands: a block is zeroed before an entry names it.
3. **Only when the vCPU holds the lock.** With one thread, the lock is not taken, and the block is zeroed in place, as before. A fresh block, a table slot, a block already backed, and a copy-on-write fault are handled as before.
4. **The count `zero_outside_bytes`** of ADR bn2d counts these blocks too.

### Criteria

- The faults' ticks and the lock's held ticks fall with the spreads apart.
- ADR qsu9's race test still loses no write. A counts-build test shows the blocks zeroed outside the lock and fails without this change.
- Every build passes, and the build is no slower (median).

### Results

Measured with ledgerbook on the machine of [ADR bn2d](../2-design/bn2d-the-zeroing-a-call-asks-for-is-done-after-the-lock.md). Another session loaded the machine (load average 5 to 10). A first batch at load 10 (`20261212T113718-152a`) is not used: the builds took twice their time.

- **Faults and the lock, met, with the spreads apart.** `belljar-step-6v-profile`, batch `20261212T113913-0972`, 5 interleaved runs of each counts build, every build's status 0. The faults' ticks: 2.06 M (1.93–2.18 M) against 3.45 M (2.99–4.84 M), 40 % less. Held: 5.69 M ticks (5.30–6.22 M) against 6.89 M (6.28–8.45 M), 17 % less. Waited: 12.4 M (9.99–17.9 M) against 17.9 M (14.4–22.3 M), within the noise.
- **The build, met in the median.** `belljar-step-6v-gate`, batch `20261212T113947-b1cb`, all 30 builds passed: 1,539 ms (1,324–1,981) against 1,850 ms (1,640–2,010) before, within the noise, and 2,569 ms (2,282–3,254) on the host, with the spreads apart.
- **Tests, met.** `a_write_into_a_block_another_thread_is_backing_is_kept` (2,000 rounds, ADR x5cd) passes, in debug and release. The new `a_block_used_before_is_zeroed_outside_the_lock_and_no_write_is_lost`, in a counts build, finds 0 bytes zeroed outside the lock without this change, and passes with it. The tests of threads, heap, file mappings, forks and processes on the hypervisor pass.

### Not verified

- The path where another thread backs the slot, or unmaps it, while the block is zeroed. The race test can reach it, but no count shows that it did.
- Less time for the build on a quiet machine.
- Windows and Linux behaviour: as in [ADR bn2d](../2-design/bn2d-the-zeroing-a-call-asks-for-is-done-after-the-lock.md), not on Windows.

## Consequences

**Positive**

- No zeroing of a whole block is left under the lock on the program's faults.

**Negative**

- A fault that zeroes takes the lock twice. Two threads that fault on the same slot at once may each zero a block, and one of them goes back.
- A thread whose address is unmapped by another thread while it is zeroed ends the run, as a fault on an unmapped address does. Before, it would have been backed first. The race is the program's.

## Alternatives considered

- **Keep zeroed blocks ready, zeroed by a vCPU that waits for the lock.** Rejected: a waiter does not know which block will be taken, and a pool of ready blocks costs memory that the world does not use.
- **Give blocks back to the host and take fresh, zero ones.** Rejected: the host backs a fresh block page by page, through faults of its own, which cost more than `dc zva` over 2 MiB.
