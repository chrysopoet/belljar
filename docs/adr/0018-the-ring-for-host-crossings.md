---
number: 0018
title: "The ring for host crossings: a host thread answers in a burst, parks after 5 us, and a call that finds it parked is an ordinary write"
type: piece
status: Approved
date: 2026-12-10
amends: []
needs: [0001, 0004, 0008, 0012, 0016, 0017]
---
# ADR 0018: The ring for host crossings: a host thread answers in a burst, parks after 5 us, and a call that finds it parked is an ordinary write

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, for belljar's phase 3 (organisation ADR 0003).

## Context

A write from a world to the host is one exit from the VM today. [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 2, plans a ring: the sentry writes the call into shared memory, a host thread answers it, and the vCPU does not exit. Its gate for step 4 is a crossing under 300 ns in a burst, a parked call under 2.5 us, and a world that calls less often than the spin time costing its host thread under 1% of a core. The idle host thread must be parked.

Measured on this Mac (Apple silicon, Hypervisor.framework), with ledgerbook, batches as listed:

| Measure | Result | Batch |
|---|---|---|
| A write to the host, today: one VM exit each | 731 ns median (five runs, 100,000 writes a world) | `20261210T113909-90df` |
| A write through the ring, in a burst | 120.6 ns median over five runs (120.3 to 121.5) | `20261210T114543-43ac` |
| A call with 20 us between calls, the host parked | 750 ns median, five runs | `20261210T114550-900d` |
| The host thread's CPU in a world of 2,000 calls 20 us apart | 12 to 14 us in all, about 0.03% of the world's time; read from the spike's log, not yet in ledgerbook | none |

The spike is `spike/ring-4b4`, a local branch that is not merged. It is measurement code: the programs `ring_burst`, `ring_sparse`, `write_burst` and the example `crossing`, with the specs in `measurements/belljar/step-4b4/`.

## Decision

1. **The ring is one page of the region, in the program's memory at `0x4100_0000`.** It holds the words `seq`, `done`, `nr`, three arguments, `claimed`, `result` and `parked`, each 8 bytes. The guest writes a request by its arguments and then `seq`, with release order. The host answers by `result` and then `done`, with release order.

2. **A request is claimed once.** Both the host thread and the guest claim a request by compare-and-swap of `claimed` from `seq - 1` to `seq`. Whoever wins serves it, so a request is answered exactly once.

3. **The host thread spins for 5 us after its last request, then parks.** Before it parks it sets `parked` (sequentially consistent), then checks once more for a request, so a request written in the meantime is served and not left to a sleeping thread. The guest and the host order these with sequentially consistent accesses on `parked` and `seq`, so one of them always sees the other's write. The thread is woken by a fallback write that comes within 5 us of the last one (decision 4).

4. **A call the host cannot serve in the ring is an ordinary write system call.** The guest reads `parked` after writing its request. If it is set, the guest tries to claim the request itself. A guest that wins the claim makes an ordinary `write` system call, which the sentry forwards to the host as today, so it costs one exit. A guest that loses waits for `done`. A fallback write within 5 us of the previous fallback wakes the parked thread, so a burst that starts while the thread sleeps returns to the ring.

5. **Remap after a boundary call (ADR 0004, decision 4) is not decided here.** It needs a measure of the footprint that the spike does not yet give (see Consequences). It is the next step.

## Consequences

**Gates**

| Gate (ADR 0004, step 4) | Result | Status |
|---|---|---|
| A crossing in a burst, median under 300 ns | 120.6 ns | Met |
| A parked call, median under 2.5 us | 750 ns | Met |
| A world calling less often than the spin time costs its host thread under 1% of a core | about 0.03% (calls 20 us apart) | Met, read from the log; to be recorded in ledgerbook with the implementation |
| An idle world's host thread is parked | 12 to 14 us of CPU in a world, the parked state between calls | Met by measurement; to be recorded as a count of parks |
| Footprint within 1 MiB of its prior level after a boundary call touching 64 MiB, and its remap | Not measured. The process footprint did not change when the guest wrote 56 MiB, so the spike cannot show the host's second charge | **Open** |

The 64 MiB of the gate cannot be touched by the program: the program's range is 62 MiB, and the stack takes some of it. The measure uses 56 MiB, and the gate is restated for the range the program has, in the amending ADR that the remap needs.

**Negative**
- The burst spins one core while it runs. Its cost is the burst's: a world that stays in a burst costs one core for as long as the burst lasts.
- A world that alternates a burst and a pause pays the wake after each pause. The wake is a thread wake-up, measured with the implementation.
- The guest's ring writes go through shared memory that the host also reads, so the sentry and the host must agree on the layout. The layout is one table in one crate, tested on both sides.

**Positive**
- A burst's write costs a sixth of an exit, and a world that never bursts costs no host core.

## Alternatives considered

- **A host thread that always spins.** A whole core for each world, however rarely it calls. Rejected: the gate of the idle thread.
- **Spinning for 50 us.** It saves a guest that calls every 5 to 50 us, at most 11% of a core. Rejected: the gate of 1%, and ADR 0004's measurement of the same trade.
- **Waking the thread on every call.** 5 to 9 us a call (ADR 0004, second sitting). Rejected.
- **A guest-side fused call.** It saves under 1% of a real program's time (ADR 0004, decision 10). Rejected.
- **A hypercall for each parked call, not an ordinary write.** The sentry would need a second path to the host. Rejected: the write path already exists and is measured at 750 ns.

## Open questions

- **The footprint remap (decision 5).** The spike's footprint does not respond to the guest's writes, so it cannot show the second charge. The next measure reads the footprint of the VM's pages (or of the host's mapping of them) directly, and is recorded with ledgerbook. Until then the remap is not built.
- **Implementation.** The spike is not product code. The product needs the ring as a port with a contract (the platform contract, and fakes that fail on demand), tests of the claim rule and of the park and wake rule, and a check that the layout table is the one the sentry uses. Those are the next PR.
