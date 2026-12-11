---
number: 0049
title: "What phase 3 still needs: the cargo build gate is not met, a build fails one run in ten"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0046, 0047, 0048]
---
# ADR 0049: What phase 3 still needs: the cargo build gate is not met, a build fails one run in ten

## Context

The loop of 2026-12-11 built ADRs 0036 to 0048 on the list of [ADR 0035](0035-what-steps-5-and-6-still-need-after-vfork.md): `fork`, signals, `poll` and `/proc`, descriptors and sockets for `cargo`, the working folder, a process that ends after its threads have stopped, and the signal and start-slot defects of ADR 0048. The gate, a `cargo build` of a pinned project in a world within 25 % of the host with its toolchain and userland from packs, is **not met**. It is for the owner to decide what comes next; nothing here is approved.

Where the gate stands, measured with ledgerbook on 2026-12-11:

- **It is not reliable.** carboy's cold build in a world passed 18 of 20 runs after ADR 0047 (batch `20261211T051217-1869`), 17, 18 and 20 of 20 with builds of ADR 0048 (batches `20261211T065350-6650`, `20261211T065807-e6fa`, `20261211T063014-af0a`). The same rate within the spread of 20 runs: about one run in ten ends with `rustc` refusing its command line. The failing output of a run on the final build is a panic of `getopts` in `rustc` ("this long-format option was given no name"), so `rustc` was started with an argument list that is not the one `cargo` built.
- **It is slow.** The last measurement of the gate (ADR 0046, `measurements/belljar/step-6b`) was about 40 % over the host. It was not repeated after the later ADRs.
- **The userland is a stand-in.** The root of the world is a copy of a Linux container's files, in `/tmp/belljar-gate`, not a pack from potion.

## Decision

Recommended, in this order. Each is one ADR, measured and built as before:

1. **Find the cause of the corrupted command line,** before any speed work: a gate that fails one run in ten cannot be timed. What is known:
   - It is **not** the end of a process while its threads run: ADR 0047 and ADR 0048 fixed real defects there (a corrupted block, and a signal that ended PID 1), and the rate did not change.
   - Eleven experiments on 2026-12-11 each changed how blocks are reused or freed (never reuse a freed block, leak on `unback`, leak in `Memory::release`, poisoning a freed block and checking it, an audit of taken blocks, a leak in `drop_space`, a quarantine of 100 ms, copying at `fork`, not releasing at `munmap`, giving no block back to the host, always taking the lock). Those that never reuse a block, or leak, gave 0 failures in 40; the others failed as often as before. It points to the reuse of a block freed by `unback` or by a release, with timing.
   - Disabling the cache of the last backed block gave 1 failure in 30 runs, which does not separate it from one in ten.
   - Recommended first step: have the sentry record, at each `execve`, the argument count and a checksum of the strings it read, and `cargo`'s own side of the same call (the same program, with its `strace`-like trace in a container, is the model), so the first run that fails shows whether the strings were wrong when the sentry read them or later.
2. **The gate's speed,** once it passes 100 runs in 100: `rt_sigsuspend` (133), `waitid` (95) and `mincore` (232), which `dash`'s `wait` makes and are not carried; the cheaper lock and the vDSO clocks of ADR 0035 item 4; `AT_HWCAP` from the vCPU (item 5). Measure each against the host before it is built.
3. **The userland from packs:** replace the copied root of `/tmp/belljar-gate` by a pack from potion, with the gate's script making the pack and not a container.
4. **Linux's own conformance tests** for the calls added since ADR 0035, with the `conformance` tool.
5. **Step 6:** Node, once the gate holds.

### What needs the owner or another machine

- **Linux and Windows platforms:** a KVM host and a Windows host. Windows behaviour is not verified; crosscheck builds and lints for Windows, and runs the tests under Wine.
- **The potion steps 2 to 4 of phase 3** belong to potion's own loop and were not touched in this one.

### Not verified

- That the host's start window (a thread handed to the host while its process is ended) is hit by a real build: the core tests cover it, and no test in a world fails without ADR 0048's second decision.
- `crosscheck` runs the tests under Wine for Windows, not on Windows.

## Consequences

- The next loop starts from item 1, unless the owner reorders the list.
- ADR 0035 stays Proposed as the record of the earlier list.

## Alternatives considered

- **Speed first.** Not recommended: a build that fails one run in ten gives a time that cannot be trusted, and the failure may be a defect in what the speed work would change.
- **Hide the failure with a retry in the gate's script.** Rejected: it would report a gate met while a program of the world is given a wrong command line.

## Open questions

- Which order does the owner choose?
