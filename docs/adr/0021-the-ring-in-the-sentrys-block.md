---
number: 0021
title: "The ring in the sentry's block, shared through a no_std crate: the sentry sends its writes to the host through the ring, with the ordinary call as fallback"
type: piece
status: Approved
date: 2026-12-10
amends: [0018]
needs: [0001, 0004, 0018, 0019, 0020]
---
# ADR 0021: The ring in the sentry's block, shared through a no_std crate: the sentry sends its writes to the host through the ring, with the ordinary call as fallback


Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0018](0018-the-ring-for-host-crossings.md) decided the ring for host crossings, and measured its gates on the spike (`spike/ring-4b4`, not merged). Building it as product code showed two things its decision 1 gets wrong.

1. **Location.** Decision 1 puts the ring at `0x4100_0000`, "in the program's memory". The program's memory is readable and writable by the program at EL0 (`layout.rs`, `PROGRAM`, `AP_EL0`). A program that writes there can forge a request, and the host would answer it. The ring must sit where only the sentry, at EL1, can reach it.
2. **Shared layout.** Decision 1 says the layout is "one table in one crate", but the product has no such crate: the host (`belljar-hvf`) depends on `belljar` (std), and the sentry (`belljar-sentry`) is `no_std` and depends on `belljar-linux`. Neither can share a constant with the other today.

Measured on the product's control block (`belljar-sentry/src/main.rs`, `layout.rs`): `CONTROL` is `0x4010_0000`, with fields to `+40`; `RESULT` is `0x4010_0100`, with fields to `+48`. Both lie in the sentry's 2 MiB block, which the program cannot access (`layout.rs`, `write_tables`: block 0 has `UXN` and no `AP_EL0`). The sentry's block has room after `RESULT`.

## Decision

1. **The ring is in the sentry's block, at `RING = 0x4010_0400`.** Its words are those of ADR 0018, decision 1, unchanged: `seq` (0), `done` (8), `nr` (16), `a0` (24), `a1` (32), `a2` (40), `claimed` (48), `result` (56), `parked` (64), each 8 bytes. ADR 0018's address `0x4100_0000` is withdrawn. A test checks that `RING` lies in the sentry's block and not in the program's range.

2. **A new `no_std` crate, `belljar-ring`, holds the layout, once.** It has the constants above, the claim rule of ADR 0018 (decision 2, `claimed` by compare-and-swap from `seq - 1` to `seq`), and the record of a write request (`nr`, the fd, the buffer and its length), decoded with checks. It depends on nothing, uses `core` only, and is depended on by both `belljar-sentry` and `belljar-hvf`. A new crate is a new build unit (the general architecture principles, 0004-architecture.md), named under organisation ADR 0001; this ADR is its decision.

3. **Only writes to descriptors 1 and 2 use the ring.** That is the set the sentry forwards today (`belljar-linux`, `Step::Forward`, and the host's `nr::WRITE` handler). Every other forwarded call keeps the ordinary call. The ring is off unless the host sets the flag `RING_ON` in the control block (`CONTROL + 48`, default 0), so a world without it behaves as before.

4. **The sentry's path.** For a forwarded write with the ring on: the sentry writes the request, then `seq`, with release order; if `parked` is set, it claims the request by compare-and-swap. A sentry that wins the claim makes the ordinary `hvc #0` write itself (the host's fallback, decision 5). A sentry that loses waits for `done == seq` and reads `result`. The waiting is a spin on `done`; the host always answers a claimed request, and its thread sets `done` with `-EIO` if it fails (decision 6), so the wait ends.

5. **The host's responder.** When the flag is set, the platform starts a thread that serves the ring (ADR 0018, decisions 2 and 3): it spins for 5 us after its last request, sets `parked` (sequentially consistent), checks once more, and parks. A fallback write within 5 us of the previous one unparks it (ADR 0018, decision 4). The thread copies the bytes from the program's memory into the same output as the ordinary write, so ordering holds (the guest waits for each answer).

6. **A failure is an answer, not a silence.** A responder that fails (a bad buffer, a panic) answers the request with `-EIO` and sets `done`, so the guest sees an error, not a hang. A malformed record (a length past the program's memory, an unknown `nr`) is `belljar_ring::Error::Malformed`, answered `-EIO`, never a panic.

7. **Remap.** The ring path copies from the program's memory, so the remap of ADR 0019 applies to it too: after each copy, the touched pages are remapped.

## Consequences

**Gates** (ADR 0004, step 4; restated from ADR 0018's table, unchanged)

| Gate | Target | Measured by |
|---|---|---|
| A crossing in a burst, median | under 300 ns | the product path: a guest of 100,000 writes of 8 bytes, host time minus an empty run, over 100,000 |
| A parked call, median | under 2.5 us | a guest that writes with 20 us between writes, the host parked |
| A world calling less often than the spin time costs its host thread | under 1% of a core | the responder's CPU over a run of writes 20 us apart, read from the thread's own clock |
| An idle world's host thread is parked | the thread is parked, not spinning | a test: after the spin time with no request, `parked` is 1 |
| Footprint after a boundary call touching 56 MiB, and its remap | within 1 MiB of the prior level | ADR 0019's measure, on the ring path |

Each is recorded in ledgerbook with spread and batch ids. A miss is fixed, or an amending ADR gives the measured reason; no gate is restated to pass.

**Negative**
- The burst spins one core while it lasts (ADR 0018).
- A new crate and a new flag in the control block: the sentry and the host now share a layout, checked by a test on both sides.

**Positive**
- The program cannot reach the ring, so a forged request is impossible by construction (a test: a program's write to `RING` faults).

## Alternatives considered

- **Keep the ring in the program's memory at `0x4100_0000`.** Rejected: a program could forge requests (Context, 1).
- **Share the constants by copying them into the sentry and the host.** Rejected: the rule is one table, and a copy drifts without a failing test.
- **Put the layout in `belljar` (the core).** Rejected: the core is `std`, and the sentry is `no_std`.
- **Route every forwarded call through the ring.** Rejected for now: only writes are measured, and the ring for other calls needs its own argument rules. Decision 3.

## Open questions

None. Decisions 1 to 7 are the recommended options; the measurements above decide the gates.
