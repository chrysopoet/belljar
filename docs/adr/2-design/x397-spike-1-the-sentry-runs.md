+++
id = "x397"
title = "Spike 1: a sentry on Hypervisor.framework"
date = 2026-12-13
needs = ["4bc4"]
amends = []
supersedes = []
+++
# ADR x397: Spike 1: a sentry on Hypervisor.framework

## Context

[ADR 4bc4](../1-product/4bc4-belljar-product.md) makes spike 1 the first step. A static aarch64 program makes a null system call, under a sentry of a few hundred lines, on Hypervisor.framework. The spike records the cost of a system call against the host's, and the start time and RAM against a microVM. It is a go if start and RAM both beat the microVM; otherwise the product stops.

**What the snapshot store leaves for the transition.** carboy's snapshot-store decision measured the snapshot store's share of answering `getdents`, `open`, `read` and `close` from a mapped image. For a whole read of 100,000 files to stay within 25% of the host, each system call, transition and dispatch together, may take at most **6.4 µs** (warm). This spike measures that transition.

**What the microVM costs.** A sandbox's microVM with a guest kernel started and ran `true` in a median of 258 ms in earlier runs (measurement `sandbox-cost`, group `true-small`, 2026-12-05). Those runs were made on an older build of that sandbox, so the spike measures it again, on the same day and machine and with the same observers.

**Why the transition should be cheap.** On Apple silicon, Hypervisor.framework runs a guest at EL1 and EL0, with its own vector table. A `svc` from EL0 is taken at the guest's EL1 without leaving the guest; only an `hvc`, or a fault in stage 2, exits to the host. That is the design's premise, and the spike tests it.

The machine is an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1.

## Decision

### The program

- **A program of one measurement,** in `measurements/belljar/spike-1/`, next to its ledgerbook specs. It is not a crate of belljar, and it is thrown away when step 4 starts the real crates. It has no dependencies: it calls Hypervisor.framework through its own `extern "C"` declarations, and is signed ad hoc with the entitlement `com.apple.security.hypervisor`.
- **The guest program** is a static aarch64 Linux ELF, written in C and built with `clang -nostdlib -static` and `ld.lld`. It makes raw `svc #0` calls and reads the virtual counter (`CNTVCT_EL0`) around each loop:
  - **`getpid`, 1,000,000 times.** The sentry answers it from memory: the null system call.
  - **`getppid`, 100,000 times.** The sentry sends it to the host with `hvc`, and the host answers. This is the cost of a boundary crossing.
  - **`write`** of its results to standard output, through the host.
  - **`exit_group`.**
- **The sentry** is a vector table and handlers in assembly, at the guest's EL1. It answers `getpid`, sends every other call to the host through `hvc`, and lets EL0 read the counter.
- **The host side** maps one region of guest memory, builds identity page tables, loads the sentry and the ELF's segments, answers what the sentry sends (`getppid`, `write` to standard output, and `exit_group`, which ends the run), and refuses any other call with its own error.
- **Each run prints one JSON object:** from the guest, the nanoseconds of a `getpid` and of a `getppid`; from the host, the time to create the VM and load the program, the time from the first guest instruction to `exit_group`, and the bytes of guest memory mapped. A `--quiet` flag prints nothing, for the start measurement. A second subcommand, `host`, times `getpid` and `getppid` on macOS, as the host's cost.
- **Tests:** the ELF loader refuses a file that is not a static aarch64 executable; the page tables map the region and nothing else; a guest call the host does not know is refused with its own error; the guest program runs to `exit_group` with the results in their bounds. This test needs the hypervisor, so it runs on the developer's Mac only.

### The measurements

Recorded with ledgerbook in belljar's workspace, 10 runs per cell, with one warm-up, interleaved.

| Measurement | Cell | What |
|---|---|---|
| `belljar-spike-1-start` | `process-vm` | `spike-1 run --quiet`: create the VM, run the program, exit. ledgerbook's `wall_time` and `peak_memory` |
| | `microvm` | That sandbox's `vm run -- true`, with its default policy (2048 MiB, 7 vCPU), on an empty workspace: the same task with a guest kernel |
| `belljar-spike-1-call` | `guest` | `spike-1 run`: `getpid_ns`, `getppid_ns`, the setup time, the run time, the guest memory |
| | `host` | `spike-1 host`: `getpid_ns` and `getppid_ns` on macOS |

### The gate

- **Go** if all three hold: the median `wall_time` of `process-vm` is below that of `microvm`; the median `peak_memory` of `process-vm` is below that of `microvm`; the median `getpid_ns` of `guest` is below 6,400 ns, the budget of carboy's snapshot-store decision.
- **Recorded beside it:** `getpid` in the guest against `getpid` on the host; the cost of a boundary crossing (`getppid`); how much of the start is creating the VM.
- **No go** stops the product, as ADR 4bc4 says.

### Results

Measured on 2026-12-09, on the machine above, in belljar's workspace. Every run passed. The figures are medians, with the range in brackets.

- **The microVM** is the sandbox's release build at commit `76bdab5`, with its runner signed. It ran `vm run -- true` with its default policy.
- **Start and memory** (batch `20261209T135242-7189`, 10 runs each, interleaved):

  | | Process VM | MicroVM |
  |---|---|---|
  | `wall_time` | 119 ms (117 to 135) | 251 ms (239 to 289) |
  | `peak_memory` | 6.1 MiB (6.1 to 6.2) | 158 MiB (156 to 159) |

  The process VM's time includes its own work: 1,000,000 `getpid` and 100,000 `getppid` calls, which took 104.5 ms of the run. Creating the VM and loading the program took 0.50 ms (0.44 to 0.60). So the start alone is about 15 ms: the process, its signature check and the VM.
- **System calls** (10 runs each):

  | | Guest | macOS |
  |---|---|---|
  | `getpid` | 31.6 ns (31.2 to 32.0), answered by the sentry | 81.7 ns (81.3 to 81.9), straight to the kernel |
  | `getppid` | 729 ns (729 to 733), sent to the host with `hvc` | 81.5 ns (80.5 to 82.1) |

  Every run made exactly 100,002 exits: the 100,000 `getppid` calls, the `write` and `exit_group`. So a `getpid` never left the guest.
- **The first runs of the start measurement did not pass,** because neither command prints a run, which ledgerbook requires. The measurement was run again with `output = "none"`. The failed runs stay in the store, in batch `20261209T133819-16ac`.

### Outcome

- **Spike 1 is a go.** The gate's three conditions hold, and each comparison's spreads do not overlap. belljar goes on to spike 2 (the approach for Linux) and spike 3 (the machine definition), as ADR 4bc4 plans.
- **A null system call is not the design's cost.** At 31.6 ns it uses half a percent of the 6.4 µs budget. What a real call costs is the sentry's work, which steps 4 to 6 measure.
- **A boundary crossing costs about 730 ns,** 23 times a call the sentry answers. So the design's rule holds: a call is answered in the world, and only a crossing of the boundary leaves it.

### Not measured, and not verified

- **System calls beyond these four.** Threads, files, signals and memory mapping belong to steps 4 to 6.
- **4 KiB pages and masked ID registers.** These belong to spike 3. The spike uses the page size the hypervisor gives it.
- **Cloning** belongs to step 7. **KVM and WHP** belong to step 9.
- **The host process confined by the App Sandbox.** The spike's host process is not confined.
- **The start compares a program that does work with one that runs `true`.** A closer pair is measured at step 4, with the same program in both.
- **The memory is for 4 MiB of guest memory** and a program that touches little of it. A toolchain's memory is measured at step 5.
- **Security.** The guest program is ours and trusted, so nothing is fuzzed in this spike.

## Consequences

**Positive**
- The riskiest claim holds: a sentry at EL1 on Hypervisor.framework runs a Linux program, and its system calls stay in the guest.
- A world holds 6.1 MiB, against 158 MiB for a microVM, so many worlds fit beside a local model.
- The guest's null system call is faster than macOS's own.

**Negative**
- Assembly and a throwaway loader, to delete when step 4 starts.
- The program makes four kinds of system call. A real program's mix is measured in steps 4 to 6.
- The microVM's figure depends on that sandbox's build and default policy at the time; the measurement records both.

## Alternatives considered

- **The spike in sandboxlab,** as a way of its `measure start`. Rejected by the owner: sandboxlab measures bare libkrun, not the sandbox's world the gate names, and the spike would be thrown away inside a kept tool.
- **A Rust guest built for musl.** More realistic, but musl's start-up makes calls the sentry would have to answer first. Rejected by the owner.
- **A Rust sentry, `no_std`, at EL1.** Closer to the product, but a runtime must be set up before anything is measured. Rejected by the owner, for step 4.
- **A crate for Hypervisor.framework** (such as `applevisor`). It saves a few declarations and adds a dependency. Rejected.
