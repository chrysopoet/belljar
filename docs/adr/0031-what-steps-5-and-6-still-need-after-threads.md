---
number: 0031
title: "What steps 5 and 6 still need after threads: processes, signals, poll and /proc, a cheaper lock, then the cargo build gate and Node"
type: deferred
status: Proposed
date: 2026-12-10
amends: []
needs: [0001, 0027, 0029, 0030]
---
# ADR 0031: What steps 5 and 6 still need after threads: processes, signals, poll and /proc, a cheaper lock, then the cargo build gate and Node

## Context

This ADR takes over the list of [ADR 0028](0028-what-step-5-and-6-still-need.md), whose first two items are built: program memory backed on first touch, up to 32 GiB ([ADR 0029](0029-program-memory-backed-on-first-touch.md)), and threads, each on a vCPU of its own ([ADR 0030](0030-threads-each-on-a-vcpu-of-its-own.md)). The phase-3 gate is a `cargo build` in a world within 25% of the host's, with its toolchain and userland from potion's packs. Step 6 is a Node harness.

The whole product was checked against the principles on 2026-12-10: format, lint, every test (the ignored ones too), crosscheck (Linux tests; Windows build, lint and tests under Wine), links, the ADR index, the README's shape, and no internal name. All pass.

## Decision

Recommended, in this order. Each is one ADR, measured and built as before:

1. **Processes.** `clone` without `CLONE_VM` and `vfork`, `execve` from the image, `wait4`, and `exit` of a child. Also `pipe2` and `dup3`, with descriptors shared by reference count, and a `dup` that shares its offset, as Linux does. Recommended form: each process has its own tables and pool blocks in the one VM. Measured against a world per process. This unblocks a shell, `git status`, and potion's step-4 criterion.
2. **Signals delivered:** `kill`, `tgkill`, `SIGCHLD`, `SIGPIPE`, a handler's frame on the stack, per-thread masks, and a sleep or wait cut short. Start with why coreutils `sort` stops on `tgkill`. It does so before threads too, even on `sort /etc/passwd`, and is probably an `abort()` after an earlier failure.
3. **`poll` on pipes, `epoll`, `eventfd`, timers,** and a `/proc` with what the toolchain reads (`self/exe`, `self/maps`, `cpuinfo`, `meminfo`).
4. **A cheaper lock.** With 8 threads making only calls, a call costs 288 ns against 33 ns alone (ADR 0030). First, calls that touch no shared state (`getpid`, `gettid`, the clocks) skip the lock. Then a vDSO for the clocks. A finer split of the state only if the gate's measurement asks for it.
5. **`AT_HWCAP` from the vCPU,** with the speed it gives measured.
6. **The gate:** `cargo build` of a pinned project in a world against the host, with the toolchain and userland from potion's packs.
7. **Step 6:** Node, once 1 to 4 hold.
8. **Protections enforced,** if a caller needs them (a thread's guard page among them), with their cost measured.

### Found while working, not yet done

- Pool exhaustion shows as `GuestFault`. It should have its own error, so a caller can tell "out of memory" from a fault.
- The quiet start rose from 85 to 152 µs with ADR 0029. About 40 µs is explained; the rest is not.
- A thread's start costs 35 µs, mostly making the vCPU. A pool of kept vCPUs would cut it, if a caller needs it.
- Ctrl-C during a run with a layer leaves a layer file with no header ([ADR 0023](0023-step-4c-a-world-writes-a-layer-and-spills.md)).
- The read speed of a spilled range is not measured.
- Each file call costs about 1 ns more since ADR 0027's dispatch. Folding the device check into the descriptor lookup would remove it.
- A program's `GuestFault` now carries `ESR_EL1`. A fault of the sentry itself (`hvc #2`) still carries the `hvc` syndrome.

### What needs the owner or another machine

- **Linux and Windows platforms.** A KVM platform needs a Linux host with KVM; Windows needs WHP on a Windows host. **Windows behaviour is not verified:** crosscheck runs the tests under Wine only.
- **The glossary terms** "pool" and "slot", in the organisation's glossary, which has another session's uncommitted edits.

## Consequences

- Until 1 is built, a world runs one process: `git` beyond its simplest commands, any shell command, `cargo` and Node do not run.
- The gate cannot be measured before 1 to 3 and potion's packs.

## Alternatives considered

- **A Linux guest kernel in a microVM for the programs that need processes.** Rejected for belljar: no guest kernel is ADR 0001's reason to exist. Another product supplies that sandbox.

## Open questions

- Does the owner accept this order, processes first?
