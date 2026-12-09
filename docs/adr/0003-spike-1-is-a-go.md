---
number: 0003
title: "Spike 1 is a go: a world with no guest kernel starts in half the time and holds a twenty-fifth of the memory of a microVM"
type: decision
status: Approved
date: 2026-12-09
amends: [0002]
needs: [0001, 0002]
---
# ADR 0003: Spike 1 is a go: a world with no guest kernel starts in half the time and holds a twenty-fifth of the memory of a microVM

Approved by the owner on 2026-12-09.

## Context

[ADR 0002](0002-spike-1-the-sentry-runs.md) runs a static aarch64 Linux program under a sentry of 75 lines of assembly, comments included, at the guest's EL1 on Hypervisor.framework. It measures the start and memory against a sandbox's microVM, and a system call against the host's. The go needs all three:

- the world starts faster than the microVM;
- it holds less memory;
- a `getpid` in the guest costs less than the 6.4 µs that the snapshot store's spike left for each call (carboy ADR 0003).

The runs were recorded with ledgerbook on 2026-12-09, on an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1, in belljar's workspace. Every run passed. The figures are medians, with the range in brackets.

- **The microVM** is the sandbox's release build at commit `76bdab5`, with its runner signed. It ran `vm run -- true` with its default policy (2048 MiB, 7 vCPU) on an empty workspace.
- **The comparisons:** for each one, `ledgerbook compare` says the spreads do not overlap.

**Start and memory** (`belljar-spike-1-start`, batch `20261209T135242-7189`, 10 runs each, interleaved, `output = "none"`):

| | Process VM | MicroVM |
|---|---|---|
| `wall_time` | 119 ms (117 to 135) | 251 ms (239 to 289) |
| `peak_memory` | 6.1 MiB (6.1 to 6.2) | 158 MiB (156 to 159) |

The process VM's time includes its own work: 1,000,000 `getpid` and 100,000 `getppid` calls, which took 104.5 ms of the run (`run_us`, below). The microVM ran `true`. Creating the VM and loading the program took 0.50 ms (`setup_us`, 0.44 to 0.60). So the start alone is about 15 ms: the process, its signature check and the VM.

**System calls** (`belljar-spike-1-call`, 10 runs each):

| | Guest | macOS |
|---|---|---|
| `getpid` | 31.6 ns (31.2 to 32.0), answered by the sentry | 81.7 ns (81.3 to 81.9), straight to the kernel |
| `getppid` | 729 ns (729 to 733), sent to the host with `hvc` | 81.5 ns (80.5 to 82.1) |

Every run made exactly 100,002 exits: the 100,000 `getppid` calls, the `write` and `exit_group`. So a `getpid` never left the guest. The CPU offers the guest a 4 KiB granule.

**The first runs of the start measurement did not pass.** Neither command prints a run, which ledgerbook required. ledgerbook ADR 0032 added `output = "none"`, built on sequester ADR 0004, and the measurement was run again. The runs that did not pass stay in the store, in batch `20261209T133819-16ac`.

**The call measurement is two specs,** `call-guest-spec.toml` and `call-host-spec.toml`, with the same measurement and groups as ADR 0002's table. A spec's `[[observe]]` entries apply to every cell, and the host's output has fewer fields than the guest's.

## Decision

- **Spike 1 is a go.** belljar goes on to spike 2 (the approach for Linux) and spike 3 (the machine definition), as [ADR 0001](0001-belljar-product.md) plans.
- **A null system call is not the design's cost.** At 31.6 ns, it uses half a percent of the 6.4 µs budget. What a real call costs is the sentry's work, which steps 4 to 6 measure.
- **A boundary crossing costs about 730 ns,** 23 times a call the sentry answers. So the design's rule holds: a call is answered in the world, and only a crossing of the boundary leaves it.

## Consequences

**Positive**
- The riskiest claim holds: a sentry at EL1 on Hypervisor.framework runs a Linux program, and its system calls stay in the guest.
- A world holds 6.1 MiB, against 158 MiB for a microVM, so many worlds fit beside a local model.
- The guest's null system call is faster than macOS's own.

**Negative**
- The program makes four kinds of system call. Threads, files, signals and memory mapping are not measured until steps 4 to 6.
- The start compares a program that does work with one that runs `true`. A closer pair is measured at step 4, with the same program in both.
- The memory is for 4 MiB of guest memory and a program that touches little of it. A toolchain's memory is measured at step 5.

## Alternatives considered

- **Record the result only in the pull request.** The result would live outside the ADRs. Rejected, as for carboy's spike 0.

## Open questions

None.
