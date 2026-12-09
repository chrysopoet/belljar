---
number: 0002
title: "Spike 1: a sentry at the guest's kernel privilege on Hypervisor.framework, against a microVM"
type: decision
status: Approved
date: 2026-12-09
amends: []
needs: [0001]
---
# ADR 0002: Spike 1: a sentry at the guest's kernel privilege on Hypervisor.framework, against a microVM

Approved by the owner on 2026-12-09.

## Context

[ADR 0001](0001-belljar-product.md) makes spike 1 the first step. A static aarch64 program makes a null system call, under a sentry of a few hundred lines, on Hypervisor.framework. The spike records the cost of a system call against the host's, and the start time and RAM against a microVM. It is a go if start and RAM both beat the microVM; otherwise the product stops.

**What the snapshot store leaves for the transition.** carboy ADR 0003 measured the snapshot store's share of answering `getdents`, `open`, `read` and `close` from a mapped image. For a whole read of 100,000 files to stay within 25% of the host, each system call, transition and dispatch together, may take at most **6.4 µs** (warm). This spike measures that transition.

**What the microVM costs.** A sandbox's microVM with a guest kernel started and ran `true` in a median of 258 ms in earlier runs (measurement `sandbox-cost`, group `true-small`, 2026-12-05). Those runs were made on an older build of that sandbox, so the spike measures it again, on the same day and machine and with the same observers.

**Why the transition should be cheap, not yet checked.** On Apple silicon, Hypervisor.framework runs a guest at EL1 and EL0, with its own vector table. A `svc` from EL0 is taken at the guest's EL1 without leaving the guest; only an `hvc`, or a fault in stage 2, exits to the host. That is the design's premise. No program of ours has run it yet.

The machine is an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1.

## Decision

### The program

- **A program of one measurement,** in `measurements/belljar/spike-1/`, next to its ledgerbook specs. It is not a crate of belljar, and it is thrown away when step 4 starts the real crates. It has no dependencies: it calls Hypervisor.framework through its own `extern "C"` declarations, and is signed ad hoc with the entitlement `com.apple.security.hypervisor`.
- **The guest program** is a static aarch64 Linux ELF, written in C and built with `clang -nostdlib -static` and `ld.lld`. It makes raw `svc #0` calls and reads the virtual counter (`CNTVCT_EL0`) around each loop:
  - **`getpid`, 1,000,000 times.** The sentry answers it from memory: the null system call.
  - **`getppid`, 100,000 times.** The sentry sends it to the host with `hvc`, and the host answers. This is the cost of a boundary crossing.
  - **`write`** of its results to standard output, through the host.
  - **`exit_group`.**
- **The sentry** is a vector table and handlers in assembly, at the guest's EL1:
  - It answers `getpid`.
  - It sends every other call to the host through `hvc`.
  - It lets EL0 read the counter.
- **The host side:**
  - maps one region of guest memory;
  - builds identity page tables;
  - loads the sentry and the ELF's segments;
  - answers what the sentry sends: `getppid`, `write` to standard output, and `exit_group`, which ends the run;
  - refuses any other call, with its own error.
- **Each run prints one JSON object:**
  - from the guest: the nanoseconds of a `getpid` and of a `getppid`;
  - from the host: the time to create the VM and load the program, the time from the first guest instruction to `exit_group`, and the bytes of guest memory mapped.
  
  A `--quiet` flag prints nothing, for the start measurement. A second subcommand, `host`, times `getpid` and `getppid` on macOS, as the host's cost.
- **Tests:**
  - the ELF loader refuses a file that is not a static aarch64 executable;
  - the page tables map the region and nothing else;
  - a guest call the host does not know is refused with its own error;
  - the guest program runs to `exit_group` with the results in their bounds. This test needs the hypervisor, so it runs on the developer's Mac only, in the local 5-minute group.

### The measurements

Recorded with ledgerbook in belljar's workspace. Every spec runs 10 times per cell, with one warm-up, interleaved.

| Measurement | Cell | What |
|---|---|---|
| `belljar-spike-1-start` | `process-vm` | `spike-1 run --quiet`: create the VM, run the program, exit. ledgerbook's `wall_time` and `peak_memory` |
| | `microvm` | That sandbox's `vm run --init -- true`, with its default policy, on an empty workspace: the same task with a guest kernel. Same observers |
| `belljar-spike-1-call` | `guest` | `spike-1 run`: `getpid_ns`, `getppid_ns`, the setup time, the run time, the guest memory |
| | `host` | `spike-1 host`: `getpid_ns` and `getppid_ns` on macOS |

### The gate

- **Go** if all three hold:
  - the median `wall_time` of `process-vm` is below that of `microvm`;
  - the median `peak_memory` of `process-vm` is below that of `microvm`;
  - the median `getpid_ns` of `guest` is below 6,400 ns, the budget of carboy ADR 0003.
- **Recorded beside it:**
  - `getpid` in the guest against `getpid` on the host;
  - the cost of a boundary crossing (`getppid`);
  - how much of the start is creating the VM.
- **No go** stops the product, as ADR 0001 says. An ADR records the result and why.

### Not measured, and not verified

- **System calls beyond these four.** Threads, files, signals and memory mapping belong to steps 4 to 6.
- **4 KiB pages and masked ID registers.** These belong to spike 3. The spike uses the page size the hypervisor gives it.
- **Cloning.** It belongs to step 7.
- **The host process confined by the App Sandbox.** The spike's host process is not confined.
- **KVM and WHP.** They belong to step 9.
- **Security.** The guest program is ours and trusted, so nothing is fuzzed in this spike.

## Consequences

**Positive**
- The riskiest claim, a sentry at EL1 on Hypervisor.framework, is tested in days.
- The transition gets a measured figure, against the budget the snapshot store left.
- The start and RAM of a world with no guest kernel are measured against a real microVM, not estimated.

**Negative**
- Assembly and a throwaway loader, to delete when step 4 starts.
- A program that makes four system calls says little about a real program's mix; steps 4 to 6 measure those.
- The microVM's figure depends on that sandbox's build and default policy at the time; the spec records both.

## Alternatives considered

- **The spike in sandboxlab,** as a way of its `measure start`. That follows the tools principle literally, but sandboxlab measures bare libkrun, not the sandbox's world the gate names, and the spike would be thrown away inside a kept tool. Rejected by the owner: it is kept with belljar's measurements.
- **A Rust guest built for musl.** More realistic, but musl's start-up makes calls the sentry would have to answer first. Rejected by the owner.
- **A Rust sentry, `no_std`, at EL1.** Closer to the product, but a runtime must be set up before anything is measured. Rejected by the owner, for step 4.
- **A crate for Hypervisor.framework** (such as `applevisor`). It saves a few declarations and adds a dependency. Rejected.

## Open questions

None. The machine definition's rows are spike 3's, and the approach for Linux is spike 2's.
