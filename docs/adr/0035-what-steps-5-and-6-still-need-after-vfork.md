---
number: 0035
title: "What steps 5 and 6 still need after vfork: fork, signals, poll and /proc, a cheaper lock, then the cargo build gate"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0030, 0032, 0033, 0034]
---
# ADR 0035: What steps 5 and 6 still need after vfork: fork, signals, poll and /proc, a cheaper lock, then the cargo build gate

## Context

The development loop of 2026-12-10 and 2026-12-11 built three of the four pieces of processes that [ADR 0032](0032-execve-the-sentry-loads-a-program.md) set out: `execve` (ADR 0032), descriptions and pipes ([ADR 0033](0033-descriptions-pipes-and-duplicates.md)), and `vfork`, `wait4` and an address space for each process ([ADR 0034](0034-processes-vfork-wait4-and-an-address-space-each.md)). The loop was closed by the owner before the fourth piece. This ADR takes over the list of [ADR 0031](0031-what-steps-5-and-6-still-need-after-threads.md), which is left as it is, and adds what the loop found. It is for the owner to decide; nothing in it is approved.

## Decision

Recommended, in this order. Each is one ADR, measured and built as before:

1. **`fork`,** the fourth piece of processes: a copy of the parent's address space. Recommended form: blocks copied on write, through entries made read-only in both spaces, with the copy's cost measured against copying every backed block at once. It unblocks a shell's pipeline and `$(…)`.
2. **Signals delivered:** `kill`, `tgkill`, `SIGCHLD` to a parent, `SIGPIPE`, a handler's frame, per-thread masks, a wait cut short. Start with why coreutils `sort` stops on `tgkill`.
3. **`poll` on pipes, `epoll`, `eventfd`, timers,** and a `/proc` with what the toolchain reads.
4. **A cheaper lock,** then a vDSO for the clocks ([ADR 0031](0031-what-steps-5-and-6-still-need-after-threads.md), item 4).
5. **`AT_HWCAP` from the vCPU,** with the speed it gives measured.
6. **The gate:** `cargo build` of a pinned project in a world within 25 % of the host.
7. **Step 6:** Node, once 1 to 4 hold.

### Found while working, not yet done

- The debug walk is 7,000 ticks under [ADR 0009](0009-step-4a-the-walk-meets-its-gate.md)'s gate after ADRs 0033 and 0034. The next change to the call path must measure it first.
- Every call costs about 1.8 ns more since ADR 0034, and about 0.24 ticks a file more since ADR 0033 in a debug build.
- The release walk is slower than the debug walk in every measurement since ADR 0033, unexplained.
- glibc's own `posix_spawn` and Rust's `std::process::Command` in a world are not verified: no program of the userland pack starts another.
- A host's `posix_spawn` of the same static program on Linux is not measured; the comparison in ADR 0034 is against macOS starting a signed program.
- clippy cannot lint the sentry for its guest target on this machine (its driver finds no `core`); the sentry is checked by its build alone.
- A world whose only thread waits on a pipe it alone could write waits for ever ([ADR 0033](0033-descriptions-pipes-and-duplicates.md)); with processes, detecting it can start.
- The items of [ADR 0031](0031-what-steps-5-and-6-still-need-after-threads.md) under "Found while working" remain: pool exhaustion as `GuestFault`, the quiet start's unexplained 70 us, a thread's start of 35 us, Ctrl-C with a layer, a spilled range's read speed, the sentry's own fault syndrome.

### What needs the owner or another machine

- **Linux and Windows platforms:** a KVM host and a Windows host. Windows behaviour is not verified; crosscheck runs the tests under Wine only.
- **The glossary terms** "pool", "slot", "process" and "address space" in a world, in the organisation's glossary, which has another session's uncommitted edits.
- **The measured comparison with NVlabs TimeTravelContainer,** deferred on 2026-12-11.

## Consequences

- The next loop starts from item 1, unless the owner reorders the list.
- [ADR 0031](0031-what-steps-5-and-6-still-need-after-threads.md) stays Proposed as the record of the list before processes.

## Alternatives considered

- **Signals before `fork`.** Not recommended: a shell's pipeline needs `fork` first, and `SIGCHLD` has little use without it.

## Open questions

- Which order does the owner choose?
