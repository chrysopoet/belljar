---
number: 0058
title: "What is still needed after the cancel and the schema check: two approvals, the speed of the build gate, and the rest of phase 3"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0047, 0054]
---
# ADR 0058: What is still needed after the cancel and the schema check: two approvals, the speed of the build gate, and the rest of phase 3

## Context

This ADR replaces [ADR 0055](0055-what-is-still-needed-after-the-whole-product-pass.md) as the list of what is open. The loop of 2026-12-11 took ADR 0055's three small items first, as it recommended:

1. **Ctrl-C, exit 130, no partial layer:** built as ADR 0056 (a `Cancel` handle in the core, watched by the platform; the command cancels on `SIGINT` through a self-pipe; `libc` on Unix). Pull request #55, open.
2. **Every JSON output and error checked against the schema:** built as ADR 0057 (`jsonschema` 0.64, a dev-dependency only; the schema allows no key it does not name). Pull request #56, open.
3. **What belljar #46 costs (ADR 0047):** measured with ledgerbook in the organisation's `measurements/belljar/step-6e`, before 29bda0f and after 0f06811, interleaved. Every kind of call (`belljar-step-6e-calls`, 10 runs each), the walk (`belljar-step-6e-walk`, 20 each) and 200 spawns (`belljar-step-6e-spawn`, 20 each) are within the noise. On each call's path #46 only moved the same code into a function. ADR 0047 is not amended.

ADRs 0056 and 0057 are built and verified, and stay `Proposed`: the AI model's approval of its own ADRs was refused by the session's permission check, so each waits for the owner. Neither depends on the other.

## Decision

Recommended, in this order.

1. **The owner approves ADRs 0056 and 0057, and their pull requests are merged.** Whichever merges second regenerates the ADR index, `Cargo.lock` and the schema snapshot, which both change.
2. **Measure the walk's gate on main, on a quiet machine.** Step 6e read 530,524 ticks (median) for the commit that step 5q read at 498,896, with a video call running on the machine. Today's figure says nothing of the 500,000-tick gate (ADR 0009, amended by ADR 0039), but the gate sat at its limit in step 5q, so it needs a measurement with nothing else running.
3. **ADR 0053, the speed of the build gate,** as it describes: image pages named in 4 KiB tables, copied on write, for a cold carboy build faster than the host's with at least 40 % less footprint, the disk unchanged, and 100 clean builds in a row. Then its options 2 to 5. Its figures need a quiet machine too.
4. **The rest of phase 3 (ADR 0051, items 3 to 5):** the toolchain and userland from potion's packs in place of the copied root in `/tmp/belljar-gate`; Linux's own system-call tests with the `conformance` tool; then Node.

### The whole product against the principles, when the loop closed

Checked on main (0ed4cb9) on 2026-12-11. The code on main is the same as at ADR 0055's whole-product pass, so that pass stands. It was run again: fmt, clippy with warnings as errors, 367 tests, the two opt-in tests of the local 30-minute group, readmecheck, linkcheck and adrindex pass, and no file of the product names a program that uses it.

| Principle | On main | Why, and what meets it |
|---|---|---|
| Command line: exit 130 and a clean Ctrl-C (general 0005) | not met | ADR 0056, pull request #55, waits for approval |
| Coding style: every `--json` output validated against its schema (general 0005) | not met | ADR 0057, pull request #56, waits for approval |
| Ambition: a row of "Our advantages" in `positioning.md` with its evidence (chrysopoet 0008) | not met | No measured comparison with the closest alternative is recorded yet. It was put off on 2026-12-11, to be proposed before step 7 of organisation ADR 0003 |
| Compatibility: Windows behaviour (general 0006) | not verified | Needs a Windows host |
| Quality: the walk's gate measured on main | not verified | Item 2 above |
| Every other principle file | met, or not applicable | As ADR 0055's pass found; nothing on main changed since |

### Needs the owner or another machine

- **Approval of ADRs 0056 and 0057.**
- **The measured comparison with the closest alternative,** for belljar's row in `positioning.md`: its scope and timing are the owner's.
- **A KVM host and a Windows host** for Linux and Windows behaviour. crosscheck builds, lints and runs the tests on Linux and under Wine; Windows behaviour is not verified.
- **Housekeeping:** ten worktrees of earlier measurements under `/tmp/belljar-00NN/b/src` (ADRs 0036 to 0046) and the local branches `work/zero-before-map`, `spike/ring-4b4`, `adr-0016-kept-region-clear` and `belljar/step-4b2-kept-image`, which the loop did not make and left as they were.
- **The `conformance` tool** is untracked in the organisation's repository, from another session. Item 4 waits until it is committed.

### Not verified

- Windows behaviour.
- A cancel that lands between a vCPU's check of the world's end and its next entry into the guest (ADR 0056).
- The walk's gate on main (item 2).

## Consequences

- Until item 1, Ctrl-C still leaves a layer file and the JSON output is checked by hand, on main.
- Nothing here is approved, and no work follows without the owner's answer.

## Alternatives considered

- **Build ADR 0053 now, on a branch.** It would stack a large unmerged change on two that wait for approval, and its figures would be taken on a loaded machine. Rejected for now.
- **Keep ADR 0055 as the list.** It no longer says what is done. Rejected.

## Open questions

- Does the owner approve ADRs 0056 and 0057?
- Build ADR 0053 next, or the gate's userland from packs (ADR 0051, item 3) first? The AI model recommends ADR 0053, as ADR 0055 did, after the walk's gate is measured on a quiet machine.
