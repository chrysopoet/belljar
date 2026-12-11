---
number: 0037
title: "What steps 5 and 6 still need after kept vCPUs: fork, signals, conformance, a cheaper lock and the clocks, then the gate"
type: deferred
status: Proposed
date: 2026-12-11
amends: []
needs: [0034, 0035, 0036]
---
# ADR 0037: What steps 5 and 6 still need after kept vCPUs: fork, signals, conformance, a cheaper lock and the clocks, then the gate

## Context

The loop of 2026-12-11 built [ADR 0036](0036-a-clean-start-kept-vcpus-and-rules-for-host-memory.md): a clean start for every program, a thread's SIMD registers from its parent, kept vCPUs, and rules for host memory the VM maps. The owner approved it and closed the loop. This ADR takes over the list of [ADR 0035](0035-what-steps-5-and-6-still-need-after-vfork.md), which stays as it is, and adds what ADR 0036 left to later work. It is for the owner to decide; nothing in it is approved.

A check of the product against the principles on 2026-12-11 found every principle met for the work so far, with these exceptions, carried below: Windows behaviour is not verified, and the debug walk's gate was not measured on a quiet machine.

## Decision

Recommended, in this order. Each is one ADR, measured and built as before:

1. **`fork`:** a copy of the parent's address space, blocks copied on write through entries made read-only in both spaces. It follows ADR 0036's rules for host memory, and its first step is belljar's own probes of a stage-2 fault, a map and an unmap.
2. **Conformance:** gVisor's system-call tests, built as aarch64 Linux programs in the Linux container crosscheck uses, packed by carboy, and run by the organisation's conformance runner with Linux as the reference. It needs `fork`, and the owner's decision on how the programs are built and packed. Each later step then reports the tests it makes pass.
3. **Signals delivered:** `kill`, `tgkill`, `SIGCHLD`, `SIGPIPE`, a handler's frame and `sigreturn`, per-thread masks. gVisor's arm64 signal frame is read as the reference for Linux's behaviour, not translated.
4. **`poll` on pipes, `epoll`, `eventfd`, timers, and `/proc`** with what the toolchain reads, with gVisor's sentry as the same kind of reference.
5. **A cheaper lock, then a vDSO for the clocks,** with the guest's counter and its virtual timer's offset measured against the host's.
6. **`AT_HWCAP` from the vCPU.**
7. **The gate:** `cargo build` of a pinned project in a world within 25 % of the host.
8. **Step 6:** Node, once 1 to 5 hold.
9. **Clone (step 7):** after a probe of sharing host memory between two machines without stale pages, designed for the cost per branch and for hard limits.

### Found while working, not yet done

- The debug walk was over [ADR 0009](0009-step-4a-the-walk-meets-its-gate.md)'s gate of 480,000 ticks for the builds before and after ADR 0036, on a machine with a load average of 4 to 5. A sitting on a quiet machine decides whether the gate holds, before the next change to the call path.
- The memory of an idle kept vCPU is not measured; ADR 0036 cites another project's figure of about 95 KiB.
- The items "found while working" of [ADR 0035](0035-what-steps-5-and-6-still-need-after-vfork.md) remain.

### What needs the owner or another machine

- **How gVisor's tests are built and packed,** and whether the conformance runner in the organisation's tools is committed (it is uncommitted there).
- **Linux and Windows platforms:** a KVM host and a Windows host. Windows behaviour is not verified; crosscheck runs the tests under Wine only.
- **The glossary terms** "pool", "slot", "process" and "address space" in a world.

## Consequences

- The next loop starts from item 1, unless the owner reorders the list.
- [ADR 0035](0035-what-steps-5-and-6-still-need-after-vfork.md) stays Proposed as the record of the list before ADR 0036.

## Alternatives considered

- **Conformance before `fork`.** Not recommended: most of gVisor's tests call `fork`, so few would run.

## Open questions

- Which order does the owner choose, and how are gVisor's tests to be built and packed?
