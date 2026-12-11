---
number: 0055
title: "What is still needed after the whole-product pass: Ctrl-C, a schema validator, one hot-path measurement, and the speed of the build gate"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0052, 0054]
---
# ADR 0055: What is still needed after the whole-product pass: Ctrl-C, a schema validator, one hot-path measurement, and the speed of the build gate

## Context

The loop of 2026-12-11 ended with a pass over belljar against the principles: its architecture, errors, command line, test groups and hot-path measurements, by reading the code, and fmt, clippy, 367 tests, the opt-in tests, crosscheck, linkcheck and adrindex by running them. [ADR 0054](0054-the-commands-exit-codes-its-layer-and-its-groups-of-tests.md) fixes what could be fixed without a decision. [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) already holds the speed work and its question. Nothing here is approved or built.

## Decision

Recommended, in this order.

1. **Ctrl-C, exit 130, and no partial layer.** The command has no signal handling, so an interrupted run exits by the signal and leaves the layer file it made before the run. Recommended: a handler that removes the layer file and exits 130. Standard Rust cannot catch the signal, so this is a dependency (`libc`, or a small signal crate) or system-call declarations written by hand, and the rules ask for the check on a dependency before one is added. Needs the owner's decision on which. Test: a run interrupted by `SIGINT` exits 130 and leaves no file.
2. **The `--json` output and every `--json` error validated against `schema` by a validator,** in the tests. The test now checks the required keys by hand. Recommended: a JSON Schema validator as a dev-dependency only, which the rules allow when it stays out of the build that ships. Needs the owner's decision on the crate.
3. **Measure belljar #46 (ADR 0047) on the call path.** It moved `wake_waiters` into the sentry's call path, and ADR 0047 says that is "not on a call's path". The review of the diff says it is. Measure the per-call cost and the walk gate before and after with ledgerbook (the specs of steps 5k to 5q do this), and if it costs, amend ADR 0047 with the figure.
4. **The speed of the build gate (ADR 0053).** The gate's speed criterion is met after ADR 0052 (+16 % on the largest project, against the 25 % limit), and the goal of a build faster than the host's is ADR 0053's question.
5. **The rest of the product's gate:** the toolchain and userland from potion's packs (ADR 0051, item 3), conformance with the `conformance` tool (item 4), and Node (item 5).

### Needs the owner or another machine

- **A dependency for items 1 and 2.**
- **A KVM host and a Windows host** for Linux and Windows behaviour. crosscheck builds, lints and runs the tests on Linux and under Wine; Windows behaviour is not verified.

### Not verified

- Windows behaviour.
- The whole-product pass read the code for most areas and ran the checks; it is not a line-by-line audit of every module.

## Consequences

- Until item 1, a Ctrl-C leaves a layer file behind, and exit 130 is not produced.
- Until item 2, a change to the output's shape that the hand-written keys do not cover is not caught by a test.

## Alternatives considered

- **Handle the signal by hand-declared system calls.** No dependency, but `unsafe` code in a command that has none. Rejected unless the owner prefers it.
- **Measure item 3 now.** It needs a build of the commit before #46 and a spec run; it was left for the owner's order, since the speed work (ADR 0053) changes the call path again.

## Open questions

- Which dependency for the signal handler (item 1) and for the validator (item 2), or neither? The AI model recommends `libc` for the handler and the `jsonschema` crate as a dev-dependency.
- Build ADR 0053 next, or items 1 to 3 first? The AI model recommends items 1 to 3 first, as they are small, and then ADR 0053.
