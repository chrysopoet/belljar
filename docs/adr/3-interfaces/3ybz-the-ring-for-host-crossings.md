+++
id = "3ybz"
title = "The ring for host crossings"
date = 2026-12-13
needs = ["4bc4", "zyq4", "sym3", "jup3", "ns8w", "7vpb", "tz8q", "8mp5"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "The ring is nine words inside the sentry's block, outside the program's range"
check = "test crates/belljar-ring/src/lib.rs::the_layout_is_one_page_of_nine_words_in_the_sentrys_block"

[[claims]]
id = "c2"
text = "A request is claimed once"
check = "test crates/belljar-ring/src/lib.rs::a_request_is_claimed_once"

[[claims]]
id = "c3"
text = "A request on the ring is claimed by exactly one answerer, even when answerers race"
check = "test crates/belljar-ring/src/lib.rs::concurrent_claims_give_each_request_to_one_answerer"

[[claims]]
id = "c4"
text = "A write to descriptor 1 or 2 is carried by the ring"
check = "test crates/belljar-ring/src/lib.rs::a_write_to_one_or_two_in_the_program_is_carried"

[[claims]]
id = "c5"
text = "A request the ring does not carry is refused rather than guessed"
check = "test crates/belljar-ring/src/lib.rs::a_request_outside_the_ring_carries_is_refused_not_guessed"

[[claims]]
id = "c6"
text = "A malformed request is refused, and no request makes the ring panic"
check = "test crates/belljar-ring/src/lib.rs::any_request_is_either_carried_or_refused_and_never_panics"

[[claims]]
id = "c7"
text = "A program's write to the ring faults, with the ring on or off"
check = "test crates/belljar-hvf/tests/ring.rs::a_program_cannot_forge_a_request_on_the_ring"

[[claims]]
id = "c8"
text = "A ring answer carries the same bytes as the ordinary call"
check = "test crates/belljar-hvf/tests/ring.rs::the_ring_carries_the_same_bytes_as_the_ordinary_call"

[[claims]]
id = "c9"
text = "An idle world's ring thread is parked after the spin time, and a call still arrives"
check = "test crates/belljar-hvf/tests/ring.rs::the_host_thread_parks_when_idle_and_the_calls_still_arrive"

[[claims]]
id = "c10"
text = "The batch is remapped once it reaches the batch size, and a single write of that size is remapped at once"
check = "test crates/belljar-hvf/src/batch.rs::a_single_write_of_the_batch_size_is_remapped_at_once"

[[claims]]
id = "c11"
text = "Writes that stay below the batch size remap nothing"
check = "test crates/belljar-hvf/src/batch.rs::writes_below_the_batch_size_remap_nothing"

[[claims]]
id = "c12"
text = "Writes far apart share one span, which is remapped whole"
check = "test crates/belljar-hvf/src/batch.rs::writes_far_apart_share_one_span"

[[claims]]
id = "c13"
text = "An empty or out-of-region write touches nothing"
check = "test crates/belljar-hvf/src/batch.rs::an_empty_or_outside_write_touches_nothing"
+++
# ADR 3ybz: The ring for host crossings

## Context

A write from a world to the host is one exit from the VM today. [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md), decision 2, plans a ring: the sentry writes the call into shared memory, a host thread answers it, and the vCPU does not exit. Its gate for step 4 is a crossing under 300 ns in a burst, a parked call under 2.5 us, and a world that calls less often than the spin time costing its host thread under 1% of a core. The idle host thread must be parked.

Measured on this Mac (Apple silicon, Hypervisor.framework), with ledgerbook:

| Measure | Result | Batch |
|---|---|---|
| A write to the host, today: one VM exit each | 731 ns median (five runs, 100,000 writes a world) | `20261210T113909-90df` |
| A write through the ring, in a burst, on the spike | 120.6 ns median over five runs | `20261210T114543-43ac` |
| A call with 20 us between calls, the host parked, on the spike | 750 ns median, five runs | `20261210T114550-900d` |

Building the ring as product code showed two things the first design got wrong. Its location was the program's own memory, which the program can write, so a program could forge a request. And the layout it named was shared by no crate: the host is `std` and the sentry is `no_std`, and neither could share a constant with the other. The product's control block lies in the sentry's 2 MiB block, which the program cannot access, and the block has room after its result area.

The remap of host pages after a boundary write was open, because the spike could not show the host's second charge on a page. It is measured below.

## Decision

### The ring

1. **The ring is in the sentry's block, at `RING = 0x4010_0400`.** Its words are `seq` (0), `done` (8), `nr` (16), `a0` (24), `a1` (32), `a2` (40), `claimed` (48), `result` (56) and `parked` (64), each 8 bytes. A test checks that `RING` lies in the sentry's block and outside the program's range.
2. **A new `no_std` crate, `belljar-ring`, holds the layout once.** It has the constants, the claim rule, and the record of a write request (`nr`, the descriptor, the buffer and its length), decoded with checks. It uses `core` only, and both `belljar-sentry` and `belljar-hvf` depend on it. A malformed record is `belljar_ring::Error::Malformed`, answered `-EIO`, never a panic.
3. **A request is claimed once.** Both sides claim a request by compare-and-swap of `claimed` from `seq - 1` to `seq`. Whoever wins serves it, so a request is answered exactly once.
4. **Only writes to descriptors 1 and 2 use the ring.** Every other forwarded call keeps the ordinary call. The ring is off unless the host sets `RING_ON` in the control block (default 0), so a world without it behaves as before.
5. **The sentry's path.** For a forwarded write with the ring on, the sentry writes the request, then `seq`, with release order. If `parked` is set, it claims the request. A sentry that wins makes the ordinary `hvc #0` write itself, which costs one exit. A sentry that loses waits for `done == seq` and reads `result`.
6. **The host's responder.** When the flag is set, the platform runs a thread that spins for 5 us after its last request, sets `parked` (sequentially consistent), checks once more for a request, and parks. A fallback write within 5 us of the previous one wakes it, so a burst that starts while it sleeps returns to the ring. The thread copies the bytes from the program's memory into the same output as the ordinary write, so ordering holds.
7. **A failure is an answer, not a silence.** A responder that fails answers the request with `-EIO` and sets `done`, so the guest sees an error and never hangs.

### The remap

8. **The host's touch of guest memory is remapped onto itself, in batches.** The host keeps the span of host pages its writes touched since the last remap, and remaps it in one call (`mach_vm_remap`) when it reaches **256 KiB**. A single write larger than that remaps at once. The batch is part of the platform adapter, not the sentry.
9. **A remap is made only where the guest is stopped:** at an exit of the vCPU, or inside a ring answer before `done` is set. Nothing is remapped while the guest runs, and not when the responder parks, since the vCPU may be running the program then. The guest is stopped in one place only: spinning on `done`.
10. **At the end of a world,** the ring's batch is remapped after its thread stops, and the vCPU's batch at `exit_group`. A failed remap is an error of the run on the vCPU's path, and answers `-EIO` on the ring's.
11. **The footprint is bounded by the batch:** at most 256 KiB of a world's touched host pages is unremapped at any moment, plus the last write.

### Gates

The gates of ADR zyq4, step 4, with the range restated: the footprint gate uses the 56 MiB that a program can touch, since its range is 62 MiB and its stack takes part of it. The gate is restated here, not in ADR zyq4, which is not edited; the owner approved the restatement under the standing instruction.

| Gate | Target | Measured by |
|---|---|---|
| A crossing in a burst, median | under 300 ns | the product path: a guest of 100,000 writes of 8 bytes, host time minus an empty run, over 100,000 |
| A parked call, median | under 2.5 us | a guest that writes with 20 us between writes, the host parked |
| A world calling less often than the spin time costs its host thread | under 1% of a core | the responder's CPU over writes 20 us apart, from the thread's own clock |
| An idle world's host thread is parked | parked, not spinning | a test: after the spin time with no request, `parked` is 1 |
| Footprint after a boundary call touching 56 MiB, and its remap | within 1 MiB of its level before the host's read | the remap measure below |

## Consequences

**Results**

- **Remap, on the spike.** A program touched 56 MiB and wrote it to the host in one call. The footprint went from 61,227,656 bytes before the host read to 119,964,320 after it, and back to 61,227,656 after the remap (residual 0). Ledgerbook batch `20261210T115451-683f`, 5 runs, release build. The first probe showed no charge, because the host read had been removed as unused; it now reads through a volatile load, and the batch with no charge is removed from the store.
- **Burst, with the remap in batches.** A burst of 100,000 writes through the ring: median 166 ns over two quiet batches (`20261210T140546-b343`, `20261210T140607-5c61`), against 125 ns without the remap (`20261210T140547-d363`). The gate is 300 ns.
- **Parked calls, with a remap per write.** 2,250 ns median (2,208 to 2,250) against 791 ns without the remap, with the host parked; batches `20261210T135628-9a2e` and `20261210T135629-315b`. This is under the gate of 2.5 us, with the remap per write, which decision 8 replaces with batches.
- **Footprint.** The process-tree sample is bimodal with or without the remap, so it does not measure this. The example's own footprint, read by the kernel, is 3.49 to 3.67 MB with the remap and 3.54 to 3.67 MB without.
- **Batch.** The batch threshold is tested by eight unit tests. With the threshold at one byte, five of them fail.

**Negative**
- The burst spins one core while it lasts. A world that alternates a burst and a pause pays the wake after each pause.
- Up to 256 KiB of a world's touched pages is charged twice until the batch fills. The bound is part of the gate.
- The sentry and the host share a layout, checked by a test on both sides, and a new flag in the control block.
- A burst's remaps add to its latency once per 256 KiB.

**Positive**
- The program cannot reach the ring, so a forged request is impossible by construction: a program's write to `RING` faults.
- A burst's write costs a fraction of an exit, and a world that never bursts costs no host core.

**Not verified**
- Other Macs and macOS versions.
- The product path's figures are measured on the spike's build and not yet by ledgerbook specs for the product; they are recorded with the implementation.

## Alternatives considered

- **Keep the ring in the program's memory.** Rejected: a program could forge requests.
- **Share the constants by copying them into the sentry and the host.** Rejected: a copy drifts without a failing test.
- **Put the layout in `belljar` (the core).** Rejected: the core is `std`, and the sentry is `no_std`.
- **A host thread that always spins.** Rejected: the cost fails the idle-thread gate.
- **Spinning for 50 us.** Rejected: at most 11% of a core for a guest that calls every 5 to 50 us, against a gate of 1%.
- **Waking the thread on every call.** Rejected: 5 to 9 us a call.
- **Remap by a thread beside the vCPU.** Rejected: it races with the guest's writes.
- **No remap for the ring.** Rejected: a 56 MiB burst would leave its footprint.
- **Route every forwarded call through the ring.** Rejected for now: only writes are measured, and other calls need their own argument rules.
