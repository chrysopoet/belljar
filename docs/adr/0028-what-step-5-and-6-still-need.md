---
number: 0028
title: "What steps 5 and 6 still need: processes, threads, pipes and signals in a world, a larger region, and then the cargo build gate"
type: deferred
status: Proposed
date: 2026-12-10
amends: []
needs: [0001, 0010, 0023, 0026, 0027]
---
# ADR 0028: What steps 5 and 6 still need: processes, threads, pipes and signals in a world, a larger region, and then the cargo build gate

## Context

Step 5 of [ADR 0001](0001-belljar-product.md) runs `git` and `cargo build` in a world. Step 6 runs a Node harness. The gate is a `cargo build` inside a world within 25% of the host's, with its toolchain and userland from packs. Since ADR 0026 and [ADR 0027](0027-step-5b-a-dynamically-linked-program-runs.md):

- a dynamically linked glibc program runs through its own loader;
- `git --version` runs, and `git status` gives git's own error;
- start-up is a median of 27 to 30 ms.

What blocks the rest was found by running the programs:

- `git` on a repository, and every shell that runs a command, call `clone` (or `fork`), `execve`, `wait4` and `pipe2`.
- `cargo` and `rustc` start threads (`clone` with `CLONE_THREAD`, the futex), wait on `epoll` or `poll`, and read `/proc/self` and `/proc/cpuinfo`.
- `rustc` needs more than the 62 MiB of program memory a world has.
- Node needs threads, `epoll`, `eventfd`, timers and signals.

## Decision

Recommended, in this order. Each is one ADR, measured and built as before:

1. **A larger region.** Program memory sized by the world, not fixed at 64 MiB, with the page-table and start costs measured: `rustc` needs hundreds of MiB.
2. **Threads.** `clone` with `CLONE_THREAD` as a second vCPU in the same VM, sharing the sentry's tables under a lock; the futex; `set_tid_address` kept per thread. Measured: the cost of a call with two vCPUs.
3. **Processes.** `clone` without `CLONE_VM` (and `vfork`), `execve` from the image, `wait4` and `exit` of a child, `pipe2` and `dup3` with descriptors shared by reference count. Recommended form: each process its own address space inside one VM, so a world stays one VM. Measured against a world per process.
4. **Signals delivered:** `kill`, `tgkill`, `SIGCHLD`, `SIGPIPE`, and a handler's frame on the stack.
5. **`poll`, `epoll`, `eventfd`, timers,** and a `/proc` with the files the toolchain reads (`self/exe`, `self/maps`, `cpuinfo`, `meminfo`).
6. **`AT_HWCAP` from the vCPU,** with the speed it gives measured.
7. **Protections enforced,** if a caller needs them, with their cost measured.
8. **The gate:** `cargo build` of a pinned project in a world against the host. Its toolchain and userland come from potion's packs, for Linux on aarch64.
9. **Step 6:** Node, once 2 to 5 hold.

### What needs the owner or another machine

- **Linux and Windows platforms.** belljar runs only on macOS's hypervisor. A KVM platform needs a Linux host with KVM, and Windows needs WHP on a Windows host. Neither machine is here.
- **The packs for the gate.** potion's userland pack (step 4) needs a real install, which the owner approves (potion's own deferred ADR).

### Found while working, not yet done

- A `dup` gives a descriptor with its own offset: Linux shares the offset between duplicates.
- Ctrl-C during a run with a layer leaves a layer file with no header ([ADR 0023](0023-step-4c-a-world-writes-a-layer-and-spills.md)).
- The read speed of a spilled range is not measured.
- Each file call costs about 1 ns more since ADR 0027's dispatch (the walk +1.7%). Folding the device check into the descriptor lookup would remove it.

## Consequences

- Until 2 and 3 are built, a world runs one single-threaded program that starts no other. `git` beyond its simplest commands, `cargo` and Node do not run.
- The gate cannot be measured before 1 to 5 and potion's packs.

## Alternatives considered

- **A Linux guest kernel in a microVM for the programs that need processes.** Rejected for belljar: having no guest kernel is ADR 0001's reason to exist. Another product supplies that sandbox.
- **Emulating `fork` by copying the whole region.** Kept as an option for decision 3, measured against an address space per process.

## Open questions

- Is the order above the owner's? It puts the region and threads before processes, because `cargo` and Node need threads and only the shells need `fork`.
