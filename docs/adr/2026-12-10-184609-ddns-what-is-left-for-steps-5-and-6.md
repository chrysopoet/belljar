# ADR ddns: What is left for steps 5 and 6, and in which order

## Context

Step 5 of [ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md) runs `git` and `cargo build` in a world. Step 6 runs a Node harness. Step 7 is clone. The gate of step 5 is a `cargo build` in a world within 25% of the host's, with its toolchain and userland from potion's packs, and reliable.

What is built toward it: threads, processes (`fork`, `vfork`, `execve`, `wait4`), signals, `poll`, `epoll`, `eventfd`, timers, `/proc` files the toolchain reads, kept vCPUs and a clean start, and an image of up to 16 GiB. The gate is met on macOS: a cold build of a pinned project, with the toolchain and userland composed from the packs into one image by the caller, is inside the 25% bar, and 100 cold builds in a row end 0. The footprint of the build is not part of the gate.

belljar runs only on macOS's hypervisor. The KVM and Windows adapters need a Linux host and a Windows host, which are not here. The crosscheck builds and lints for Windows and runs the tests under Wine, which do not run the sentry.

## Decision

### The gate stays a rule

1. **The gate counts every run.** A cold `cargo build --release --offline` of the pinned projects runs on the host and in a world, interleaved, with the toolchain and userland from packs kept by digest. A run that fails is a failure. The gate's script does not retry, because a retry would report a gate met while a program of the world is given a wrong command line.
2. **A change to the call path is measured first.** The walk's gate of [ADR zyq4](2026-12-09-180331-zyq4-speed-ring-and-gates.md) is measured on a quiet machine before the next change to the call path, since a loaded machine says nothing about a gate that sits near its limit.

### What is left, in this order

Each item is its own ADR, and is measured against the host before it is built.

3. **The speed and the footprint of the build,** as [ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md) sets them: its remaining options after the image's pages are named in 4 KiB tables. The aim is a build faster than the host's with less memory.
4. **The calls and costs still open:**
   - `waitid` and `mincore`, which a shell's `wait` makes and the sentry does not answer.
   - A cheaper lock, then a vDSO for the clocks, with the guest's counter and its virtual timer's offset measured against the host's.
   - `AT_HWCAP` from the vCPU, so a C library can pick its fast routines. It is 0 now.
   - Protections enforced (a thread's guard page among them), only if a caller needs them, with their cost measured.
5. **Conformance.** gVisor's system-call tests and the Linux Test Project are built as aarch64 Linux programs, packed by carboy, and run by the `conformance` tool with Linux as the reference. Each later step reports the tests it makes pass. A signal frame, `epoll` and the rest are read against Linux's behaviour, not translated from another sentry.
6. **Step 6: the Node harness,** once the calls it needs hold. A turn runs, and a tool call (`fork` and `exec`) is measured.
7. **Step 7: clone,** after a probe of sharing host memory between two machines without stale pages. It is designed for the cost per branch and for hard limits.

### What needs the owner or another machine

- **How the conformance programs are built and packed.**
- **The KVM and Windows platforms:** a Linux host with KVM and a Windows host with WHP. Windows behaviour is not verified.
- **A measured comparison with the closest alternative,** for the product's positioning. Its scope and timing are the owner's.

## Consequences

- Until items 4 to 6 are built, a program that needs those calls does not run, and Node does not run.
- The gate is met, so a change that slows the build is judged against the 25% bar again.

## Alternatives considered

- **A Linux guest kernel in a microVM for the programs that need processes.** Rejected: having no guest kernel is [ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)'s reason to exist. Another product supplies that sandbox.
