---
number: 0051
title: "What phase 3 still needs after the zeroing fix: the speed of the build gate, its userland from packs, conformance and Node"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0050]
---
# ADR 0051: What phase 3 still needs after the zeroing fix: the speed of the build gate, its userland from packs, conformance and Node

## Context

[ADR 0050](0050-a-block-used-before-is-zeroed-before-its-entry-names-it.md) fixed the cause of the cargo gate's failures, which [ADR 0049](0049-what-phase-3-still-needs-the-cargo-build-gate-is-not-met.md), a deferred ADR that this one replaces as the list of what is open, left open. carboy's cold build in a world now passes 100 runs in 100 (ledgerbook `belljar-step-6c-carboy`, batch `20261211T080134-3de2`), so the reliability criterion is met. The speed criterion is not: ADR 0046 measured the world about 40 % over the host, and that measurement was not repeated after ADRs 0047 to 0050. Nothing in this ADR is approved, and nothing in it is built.

## Decision

Recommended, in this order. Each item is one ADR, measured as before.

1. **Measure the gate against the host again, first.** Run `measurements/belljar/step-6b` (the build gate, three projects, host and world, interleaved) under ledgerbook now. Without this number the speed work has no target to meet, and ADR 0046's figure is stale.
2. **Speed, only where that measurement points.** The lead from ADR 0050's debugging: once a world's layer holds any change, every file mapping is copied in full under the sentry's lock, including the read-only text of `librustc_driver` (about 150 MB) for each `rustc`. The fix that keeps the same answer is an API in carboy that says whether a path is still the image's own, so the sentry can map the image's bytes. carboy is another product: that API is a proposed ADR in carboy's repository, for its owner. The other items of ADR 0049 (`rt_sigsuspend`, `waitid`, `mincore`, the cheaper lock, vDSO clocks, `AT_HWCAP`) wait for the measurement of item 1 to show that they are where the time is.
3. **Userland from packs.** Replace the copied root in `/tmp/belljar-gate` with a pack from potion, made by the gate's script (`make-root.sh`). Potion's own steps 2 to 4 belong to potion's loop.
4. **Conformance.** Run Linux's own tests for the system calls added since ADR 0035 with the `conformance` tool, and record which pass.
5. **Node (step 6 of ADR 0003).** The harness on Node, once items 1 to 4 hold.

### Needs the owner or another machine

- **A KVM host and a Windows host** for Linux and Windows behaviour. crosscheck builds and lints for Windows and runs the tests under Wine; Windows behaviour is not verified.
- **Whether to extend `ledgerbook`** if item 1 needs a measurement it cannot make. None is known to be missing now.

### Principles not yet met (found while closing the loop)

- **ADR 0050 needed an owner's approval** to be approved, which the owner gave on 2026-12-11. This ADR is `deferred` and stays Proposed, as the loop requires.
- **The glossary has no entry for `pool` or `physmap`**, which the sentry's code and ADRs 0029 and 0034 use. The general coding-style rule and the glossary rule need the terms added, in a change of their own.
- **No whole-product principles pass was run on belljar** when this loop closed. Only the change of ADR 0050 was checked, with `principles-check`. The rest is open.

### Not verified

- Windows behaviour (crosscheck builds, lints, and runs the tests under Wine, which do not run the sentry).
- The speed of the gate against the host, after ADR 0050 (not measured; item 1).
- Whether a real build ever hits the start window of ADR 0048 (only the core tests cover it).

## Consequences

- The gate's reliability is met; its speed is not, and this ADR does not say it is.
- Nothing here is approved, and no work follows without the owner's answer to the question below.

## Alternatives considered

- **Speed first, before measuring the gate again.** Rejected: the target (within 25 % of the host) is a number that needs the current measurement to be meaningful.
- **Userland from packs before speed.** Rejected for now: a pack changes the measured world, so it should follow a measurement that the speed work is judged by, or the two would be mixed in one figure.

## Open questions

- Which order does the owner choose, and is item 2 to go ahead on its carboy ADR, which is for carboy's owner?
