---
number: 0009
title: "Step 4a: the walk meets its 20 ms gate: a system call that does not synchronize context, a sentry of general registers with unaligned loads, small descriptors, and carboy's lookup of one name; two bugs fixed, and the test programs built for the Mac only"
type: piece
status: Approved
date: 2026-12-10
amends: [0007, 0008]
needs: [0004, 0006, 0007, 0008]
---
# ADR 0009: Step 4a: the walk meets its 20 ms gate: a system call that does not synchronize context, a sentry of general registers with unaligned loads, small descriptors, and carboy's lookup of one name; two bugs fixed, and the test programs built for the Mac only

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options.

## Context

[ADR 0008](0008-step-4a-measured-gates-and-the-open-gaps.md) recorded the whole read of `ws-100000` in a world at a median of 31.5 ms against the 20 ms gate of [ADR 0007](0007-step-4a-a-static-program-reads-an-image.md), and moved the gate to step 4b. A later analysis showed that 4b cannot meet it: the walk makes 12 VM exits in all, so the ring of [ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) (decision 2), which speeds up a crossing to the host, has nothing to speed up. The time is in the guest: about 400,000 system calls, each a trap into the sentry and the sentry's answer. On 2026-12-10 the owner asked for everything that can be done to meet the gate in 4a, and for the crosscheck failure (the test programs need `clang`, which the crosscheck image does not have) to be fixed in belljar, with no change to the tool.

What was found, in order of size:

- **A trap costs 34 ns, and the hardware can do it in 21.** The guest runs with `SCTLR_EL1.EIS` and `EOS` set, so taking a system call and returning from it are context-synchronizing events, as an implicit `isb` on each side. The CPU has FEAT_ExS, which lets a kernel clear both: with them clear, a null call (a `close` of a bad descriptor) costs about 21 ns ([Arm's SCTLR_EL1](https://arm.jonpalmisc.com/latest_sysreg/AArch64-sctlr_el1)). Whatever the two bits, the CPU still synchronizes ESR, FAR, ELR and SPSR on entry and PC and PSTATE on return. What is lost is only the implicit `isb` for the sentry's own earlier writes to system registers.
- **The sentry was built for `aarch64-unknown-none`, which allows SIMD and requires aligned loads.** The compiler used `q0` to copy a value in the sentry. The vectors save only the general registers, so **a system call changed the program's SIMD registers** (a bug: Linux keeps them). The target's `strict-align` also turned every unaligned load of carboy's tables, which are read in place, into byte loads. The sentry runs with the MMU on, over normal memory, with alignment checks off (`SCTLR_EL1.A` is 0), so an unaligned load is legal and is one instruction.
- **The sentry's work was about 2× what it needs.** A descriptor slot held a whole folder iterator, with a copy of the image's handle, so each open and close moved some hundreds of bytes. Each read looked the file's entry up again. carboy's `resolve` could not give back an entry for a path borrowed for one call, so each open looked its entry up twice. A lookup, its open and the reads each wrote the same read-set bit with an atomic. carboy's ADR 0012 changes the carboy half.
- **A bug in the run's ticks.** The run's elapsed ticks were the host's counter at the end minus the guest's counter at the start. The two are different clocks: the guest's counts while the Mac sleeps, and the host's does not. After the Mac slept, a 15 ms walk reported 153,068,588,512 ticks, about 1.8 hours.
- **A defect in the sentry's build.** `belljar-hvf`'s build script rebuilt the sentry only when `belljar-sentry` changed, not when `belljar-linux` or carboy, which it links, did. A test of a change could run the old sentry.

## Decision

1. **The gate is met in step 4a, and ADR 0008's decisions 1 and 2 are replaced.** Step 4b no longer carries the read's gate. It builds the ring and the memory decisions of ADR 0004 for what they are for: crossings to the host, and memory given back.
2. **A system call's entry and return do not synchronize context, where the CPU allows it.** The Hypervisor.framework adapter reads the vCPU's `ID_AA64MMFR1_EL1`. Where its field ExS (bits 47 to 44) is not 0, it clears `SCTLR_EL1.EIS` and `EOS`; otherwise both stay set, as they are RES1 there (`belljar_hvf::layout::sctlr`). **From now on, any write of the sentry to a system register, or any change to its page tables, is followed by an explicit `isb` (and the barriers the architecture asks for) before it returns to the program.** No such write exists in the sentry now.
3. **The sentry is built for `aarch64-unknown-none-softfloat`,** which uses the general registers only, as a kernel does, so a system call keeps the program's SIMD registers. It is built with `-strict-align`, as decision 2's alignment checks are off, and with LSE atomics, as before. The rustup target `aarch64-unknown-none-softfloat` replaces `aarch64-unknown-none` as the build's requirement; `belljar-hvf`'s build script names the command that installs it.
4. **A descriptor is a small value, and a file's descriptor holds its bytes.** A slot is `Copy`: a file is its entry number, its bytes in the image and its offset; a folder is its number and its position. A read copies from the bytes it holds, with no lookup. A listing in several calls resumes with carboy's constant-time `nth`. `getdents64` checks the program's buffer once. Open uses the entry `resolve` gives (carboy ADR 0012). A read checks only the bytes it copies, so a read at a file's end touches no memory of the program.
5. **The run's elapsed ticks are the guest's,** its end minus its start, both written by the sentry. The host's counter is not used for them.
6. **The sentry is rebuilt when any crate it links changes:** its own sources, `belljar-linux` and carboy's core, and their manifests.
7. **The test programs are built only for macOS on Apple silicon** (amends ADR 0007, "The crates and where each is built"). `belljar-testkit`'s build script builds them, and the crate gives them and the platform contract, only when the target is `aarch64-apple-darwin`; the fake platform exists everywhere. Every test and example that runs a program is for that target alone. A build for Linux or Windows needs neither `clang` nor `ld.lld`, so `crosscheck` passes with its image unchanged.
8. **carboy is a path dependency of its checkout beside belljar's,** `../../carboy/src`, as ADR 0008's decision 4 required before a merge.
9. **The measurements are kept and run by specs,** in the organisation's `measurements/belljar/step-4a`: `walk.toml` (the gate), `parts.toml` (the walk taken apart), `calls.toml` (each call's cost) and `footprint.toml`. A spec's setup packs `ws-100000` with carboy's own `measure` example and writes the test programs to a fixed folder with `belljar-testkit`'s new `programs` example, so a spec names a program by a path that stays the same. `read_tree` takes the part of the walk to do as its second argument, and `bench_calls` prints one JSON object.

### Measured

With ledgerbook, in belljar's workspace, on the Apple M5 Pro, ticks of the guest's 24 MHz counter:

| Measure | Before | After | Gate | Batch |
|---|---|---|---|---|
| The whole read of `ws-100000`, one walk in a world, median (min to max), 10 runs | 755,930 ticks, 31.5 ms | **372,369 ticks, 15.5 ms** (368,357 to 377,883) | at most 480,000 ticks, 20 ms: **met** | before `20261210T015328-9567`, after `20261210T085412-a630` |
| The same, with carboy at `main` and the rest of this ADR | | 464,184 ticks, 19.3 ms (458,207 to 480,028) | | `20261210T085727-7c17` |
| A 64 MiB image read whole: footprint added, 5 runs | under 1 MiB | **0 bytes** in every run | under 1 MiB: **met** | `20261210T085439-7f8c` |

The walk taken apart (`parts.toml`, batch `20261210T085536-5673`, medians of 10): the folders alone, listed and opened, 43,867 ticks (1.8 ms); with each file opened and closed, 238,610; with one read of each, 303,785; the whole walk, with the read at each file's end, 372,274. So each of the 100,001 files costs about 81 ns to open and close, 27 ns for its first read and 28 ns for the read at its end. A trap is about 20 ns of each call.

Each call's cost (`calls.toml`, batch `20261210T085236-397c`, medians of 10, ns per operation): a null call 20.2; an open and close of a file in its folder 67.7; of a folder by one name 61.3; of a file by two names 97.0; an open that finds nothing 39.7; a read of 64 bytes with a seek back 41.9; `fstat` 22.8; an open, a listing of 100 entries and a close 1,088. The guest's plain arithmetic was the same before and after (`compute_100m`, 3.23 million ticks), so the machine was not slowed meanwhile.

How each change was found, in development runs before the specs (not in ledgerbook, given for the order of size only): building for soft-float with `-strict-align` took the walk from about 27 to 24 ms, clearing EIS and EOS from 24 to about 20 ms, and the small descriptors from about 30 to 27 ms; carboy's ADR 0012 is measured above.

### Tested

- **The SIMD registers are kept across system calls:** the program `simd_kept` fills `v0` to `v31`, opens, reads and closes, and checks each register. It is in the contract every platform passes. It failed (status 10) with the sentry built for `aarch64-unknown-none`, and passes now.
- **The run's ticks are the walk's, on one clock:** the tree test checks that the run's elapsed ticks hold the walk's own count and less than 100 ms more. With the host's end tick, it fails on this Mac since it slept.
- **SCTLR_EL1 for each case of ExS:** a unit test of `sctlr`, which runs on every system.
- The answers of `belljar-linux` (unit, property and fake-memory tests), the platform contract, the CLI, the consumer and the footprint test pass, on the Mac.

## Consequences

- The read is under its gate with 22% to spare, at 15.5 ms, against the host's 2,106 ms for the same read ([ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md), decision 8).
- Of the 15.5 ms, about 8 ms is the 400,000 traps at about 20 ns each, which only fewer calls can reduce, and the rest is the answers.
- The sentry gives up the implicit `isb` on each call. A later sentry that changes a system register or a page table in a call must add the barrier itself (decision 2). Step 5's `mmap` and `mprotect` are the first such changes.
- The sentry needs the rustup target `aarch64-unknown-none-softfloat`.
- **The programs' behaviour on a real Linux kernel is not verified.** A conformance test that runs the same programs on Linux as an oracle (ADR 0001, Supported systems and tests) would need `clang` and `ld.lld`, or a musl target, in the crosscheck image. That changes a tool, so it is the owner's decision, and it is recorded in the deferred ADR of this loop.
- Linux and Windows are built and linted, and the Linux tests that need no hypervisor run in `crosscheck`. Windows behaviour is not verified. Hypervisor.framework runs on this Mac only.
- Content damage in an image is still not refused on the host (ADR 0008, decision 3): it is carboy's to add.
- **ADR 0007's fuzz target for the path reader and the `getdents` writer is not built.** Coverage-guided fuzzing needs `cargo-fuzz` and a nightly toolchain, tools this loop does not install. The seeded property tests of `belljar-linux` (random calls, arguments, paths and buffer sizes, never a panic, every answer valid, each entry listed once) stand meanwhile. It is in the loop's deferred ADR.
- `belljar-consumer`'s `tests/architecture.rs` reads every crate's manifest and fails on a dependency its rule does not allow, as the architecture principles ask of the build.
- The command's root help ends with a start-here text, and a test parses each command in it, as the command-line rules ask.

## Alternatives considered

- **Restate the gate.** Rejected, as in ADR 0008: the gate holds, and is met.
- **Save and restore the SIMD registers in the vectors.** Keeps a SIMD target, at about 512 bytes stored and loaded on every call. Rejected: the sentry has no need of SIMD, and a kernel's rule (general registers only) costs nothing.
- **Keep EIS and EOS set and add nothing.** About 13 ns more on each of the 400,000 calls, 5 ms of the read. Rejected: the sentry writes no system register in a call, so the synchronization buys nothing now, and decision 2's rule keeps it correct later.
- **A fast path in the sentry for a name with no `/`.** Rejected: resolution is carboy's (carboy ADR 0012 puts it there).
- **Batch the traps through the ring (ADR 0008, decision 2).** Rejected: the walk exits 12 times; the cost is the traps inside the guest, which a ring does not touch.
- **Add `clang` to the crosscheck image.** Rejected by the owner for now: a tool change, and the programs run only on the Mac's platform today.

## Open questions

None. The conformance oracle on a real Linux kernel waits for the owner's decision on the crosscheck image, and is in the loop's deferred ADR.
