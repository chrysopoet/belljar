---
number: 0004
title: "Speed, memory and image reads after spike 1: a kept VM, a ring to the host, images and clones mapped from files, and file calls through carboy's crate"
type: decision
status: Approved
date: 2026-12-09
amends: [0001]
needs: [0001, 0003]
---
# ADR 0004: Speed, memory and image reads after spike 1: a kept VM, a ring to the host, images and clones mapped from files, and file calls through carboy's crate

Decisions 1 to 7 were approved by the owner on 2026-12-09. Decisions 8 to 16, on reading an image in a world, were added later the same day from carboy's ADR 0004 and a review of the two ADRs together. The owner chose to keep them in this ADR rather than a new one, which sets aside the rule that an approved ADR is not edited (general principle 0007), so the whole ADR was Proposed again; the owner approved it, with decisions 8 to 16, on 2026-12-09.

A second sitting of probes, the same evening, measured what the first left to step 4 or to an open question: the floor of a system call, a ring whose host thread parks, handing freed memory out again, the host's touch of guest pages, and decision 9's probe of files read or mapped ([The second sitting](#the-second-sitting)). It changes decisions 2, 4, 5 and 9, and the improvements recommended for implementation, with the step and the phase of the organisation's ADR 0003 that builds each, are in [What is implemented](#what-is-implemented).

A third sitting measured the open questions that a probe could answer: a pool of started processes, many worlds mapping one image, part of a file read or mapped, and the warm reserve ([The third sitting](#the-third-sitting)). It changes decisions 1, 3, 5 and 9, the improvements recommended for implementation, and the open questions. The owner chose to merge it into this ADR rather than keep it apart, so the ADR was Proposed again.

A fourth sitting, on 2026-12-10, traced real programs in a Linux container for the two questions left to a real program: whether a shim for fused calls is worth it, and how soon programs take back the memory they free ([The fourth sitting](#the-fourth-sitting)). It changes decisions 5 and 10. The owner's choices of 2026-12-10 on the other open questions (one VM for each world, a reserve of 64 MiB, the memory snapshot in carboy's file of extents) are in decisions 5 and 6. The owner approved the third and fourth sittings' changes on 2026-12-10.

## Context

### The gains at a glance

Measured with ledgerbook on 2026-12-09, on an Apple M5 Pro with 15 cores and 24 GiB, on macOS 27.2.1. Every figure is a median. The batches and the spreads are in [What was measured](#what-was-measured).

- **Host:** the same work done by a macOS process, with no VM. Where no host figure exists for the same work, the cell says so.
- **Baseline:** the way spike 1 does it ([ADR 0003](0003-spike-1-is-a-go.md)), measured by spike 1 or by the probes' same code path: a new VM for each world, every crossing to the host an `hvc`, the program copied into guest memory. Spike 1 has no clone and gives nothing back, so those rows name the baseline they use instead.
- **After:** the way this ADR decides.

Each gain is the baseline divided by the after-value, for the same work. Where the after-value is slower, the cell says so.

| What | Host | Baseline | After | Gain | After against the host |
|---|---|---|---|---|---|
| A new world's VM, in a process that has one | not measured | a new VM for each world: 72 µs ⁵ | a kept VM, reset: **1.2 µs** | **60×** | not measured |
| A world's start, from its process to its exit, with no pool ⁸ | 3.7 ms, an entitled C program that returns (no VM) | a microVM running `true`: 251 ms (ADR 0003) | **6.0 ms** (5.8 to 6.1) | **42×** | 1.6× slower |
| A world in a waiting pool process, the round trip over a pipe ¹¹ | not measured | a new process for each world: 6.0 ms | **5.8 µs** (5.3 to 11.6); the first in a process 34 µs | **about 1,000×** | not measured |
| A system call the sentry answers (`getpid`) | 81.7 ns | spike 1: 31.6 ns | 35 ns ² | 0.9×, 10% slower | 2.3× faster |
| A system call that crosses to the host | 81.5 ns | spike 1: 729 ns, an `hvc` | **183 ns**, a ring ³ | **4.0×** | 2.2× slower |
| An image: load and a first pass over 64 MiB, 4 KiB pages ⁴ | about 2.6 ms: 0.40 ms mapped, then 134 ns a page | a copy into guest memory: about 11.4 ms (6.2 ms, then 319 ns a page) | mapped: about **4.8 ms** (0.26 ms, then 278 ns a page) | **2.4×** | 1.8× slower |
| Footprint after reading the image | 0.03 MiB | copy: 128.5 MiB | mapped: **0.45 MiB** | **128 MiB less** | 0.4 MiB more |
| Eight worlds reading one 64 MiB image: footprint of each ¹¹ | not measured | a copy each: 128.5 MiB, 1,028 MiB in all | mapped: **0.47 MiB**, 3.75 MiB in all | **273× less** | not measured |
| Warm read of a page | 4.1 ns | copy: 4.8 ns | 4.4 ns | the same | the same |
| First touch of a 16 KiB page of new memory | 732 ns | spike 1: 1,277 ns | 1,277 ns ⁶ | none, by design | 1.7× slower |
| Giving back 64 MiB that was used | 233 µs, to 0.03 MiB | not in spike 1: 64 MiB stays charged | **253 µs, to 0 MiB** | **64 MiB given back** | the same time |
| A 64 MiB clone, 16 MiB written: time | not measured | not in spike 1: a full copy, 4.3 ms | **0.35 ms** | **12×** | not measured |
| The same clone: footprint | not measured | a full copy: 80.5 MiB | **16.45 MiB** | **4.9× less** | not measured |
| 1,000 files of 1 MiB read whole, warm ⁹ | 56.4 ms with `pread`; 21.9 ms mapped | copied as by `read`: 38.3 ms | mapped: **22.1 ms** | **1.7×** | 2.6× faster than `pread`; the same as mapped |
| A crossing when the guest calls every 1,000 µs ¹⁰ | not measured | a spinning ring: 204 ns, a whole core | a parked thread, lazy: 2.1 µs, **0% of a core** | 10× slower, a core freed | not measured |
| Resident memory of a world's process | 1.77 MiB, a C program that returns (not the same work) | spike 1: 6.1 MiB | 6.34 MiB | none ⁷ | not measured |

For comparison, a microVM with a guest kernel took 251 ms to run `true`, with a peak of 158 MiB (ADR 0003).

1. The host's figure for the same work with no VM is not measured: a world is a process and a VM, and the process is the 3.7 ms of the entitled C program. Timed with sequester ADR 0005's wait, the process's own end is seen at once (see the start below).
2. The probes' sentry checks for three more calls before it answers `getpid`. That is the cost of the probe's extra paths, about 3 ns; spike 1's sentry is faster by that much.
3. The ring is a round trip with a polling host thread on another core, one request outstanding at a time. It is not the same operation as an `hvc` answered on the calling vCPU, and it spends a host core while the thread spins.
4. Load is the setup only, so it is not compared alone: it leaves out the first pass, which is where the copy's cost falls (decision 3). The per-page figures are the first read, over 16,384 pages. The host column uses the same arithmetic.
5. A new VM for each world, in a process that already had one (`belljar-tuning-1-reuse`). The first VM of a process costs 719 µs, and is not the baseline.
6. A first touch is the hypervisor's mapping of the page. Nothing done before it makes it cheaper (decision 7). A kept VM keeps its warm memory, so a world mostly avoids it.
7. Linking Hypervisor.framework adds 3.8 MiB of resident memory, most of it shared pages, and only 0.5 MiB of the process's own footprint (`belljar-footprint`, batch `20261209T152327-f40c`). A VM alive adds 0.6 MiB more. It also adds about 1 ms of start-up.
8. Measured on the same machine with sequester ADR 0005's wait, as the start below. Its figure is a wall time from the start of the process to its exit, so it includes the process's own start.
9. The second sitting, decision 9's probe. Spike 1 reads no file, so the baseline is the guest copying each file as a `read` does. On the first pass, where the hypervisor maps the pages, the mapping gains only 1.16× (114.4 against 98.4 ms).
10. The second sitting's ring. In a burst, calls closer than 5 µs, the ring stays at 150 to 190 ns (decision 2).
11. The third sitting. The pool's world includes the pipe both ways. A copy of the image is charged twice its size to each process.

### What was left open

[ADR 0003](0003-spike-1-is-a-go.md) found that a world with no guest kernel starts faster and holds less memory than a microVM. It left these unknown:

- what a world's start and memory are made of;
- what a crossing to the host costs, and how to make it cheaper;
- what a guest's memory costs on Hypervisor.framework: when it is charged, how it is given back, and how an image and a clone are best mapped.

A program of probes answered them, before the real crates of step 4 are written. It reuses spike 1's loader and page tables. It adds a sentry with more ways to reach the host, a guest driven by a control block, and host probes that do the same work with no VM. Every run is recorded with ledgerbook in belljar's workspace. Figures are medians, with the range in brackets. Memory is `phys_footprint`, the figure macOS charges, read with `task_info`, unless it says resident memory.

The program has tests (the local 5-minute group), so the figures do not rest on the probes alone. They check:

- that the footprint read agrees with the kernel's own;
- that the extra regions are mapped exactly where they should be;
- that the guest's clock agrees with the host's;
- that every probe ends with its own checks passed, such as an image's checksum, the host seeing the guest's writes, and a clone's source unchanged.

### What was measured

**Start and memory of a process** (`belljar-tuning-1-start`, batch `20261209T143919-0fe8`, 20 runs each). Peak resident memory:

| Program | Peak resident memory |
|---|---|
| The system's `true` | 1.06 MiB |
| A C program that returns | 1.77 MiB |
| The same, linked with Hypervisor.framework | 5.53 MiB |
| The probes' Rust program, returning at once | 5.75 MiB |
| A whole world whose guest exits at once | 6.34 MiB |

Linking the framework costs 3.8 MiB of resident memory, but only 0.5 MiB of the process's own footprint, which is what macOS charges it. The rest is shared pages. A VM alive adds 0.6 MiB of footprint, and the Rust program 0.2 MiB (`belljar-footprint`, batch `20261209T152327-f40c`, 20 runs per cell):

| Program | Footprint (charged) | Resident (shared pages included) |
|---|---|---|
| A C program that returns | 1.20 MiB | 1.75 MiB |
| The same, linked with Hypervisor.framework | 1.67 MiB | 5.50 MiB |
| The same, with a VM alive | 1.78 MiB | 5.64 MiB |

The wall times of the earlier runs stepped at 6 and 12 ms, the supervisor's 5 ms poll; with sequester ADR 0005 built, the steps are gone (see the start below), and the earlier wall times are not used.

**The start of a world** (`belljar-tuning-1-start`, batches `20261209T151226-3e05` and `20261209T151229-c9ee`, 20 runs each, after sequester ADR 0005; the old build, batches `20261209T151224-8421` and `20261209T151227-7539`, read 6.5 ms for every cell, the poll's step, and is not used). Wall time, median:

| Program | Wall time |
|---|---|
| The system's `true` | 2.4 ms |
| A C program that returns | 3.6 to 3.8 ms |
| The same, with the hypervisor entitlement | 3.7 ms |
| The same, also linked with Hypervisor.framework | 4.7 to 4.8 ms |
| The probes' Rust program, returning at once | 5.1 to 5.2 ms |
| A world whose guest exits at once | 5.8 to 6.1 ms |
| Creating a VM, mapping 4 MiB, a vCPU, and destroying them | 5.8 ms |

So the process is most of a world's start: a process that links the framework costs 4.7 ms, and a world adds 1.1 to 1.3 ms to that. Linking the framework costs about 1 ms of start-up, once per process.


**A world when the process is kept** (`belljar-tuning-1-reuse`, batch `20261209T143813-1e1e`, 10 runs of 50 worlds):

| | Per world |
|---|---|
| The first VM of a process | 719 µs (636 to 1019) |
| A new VM, in a process that had one | 72 µs (65 to 93) |
| One VM kept, its memory loaded and its vCPU reset | 1.2 µs (1.2 to 1.3) |

**A crossing to the host** (`belljar-tuning-1-calls`, batch `20261209T143813-4c42`, 10 runs of 100,000 calls; the host's figures are spike 1's, `belljar-spike-1-call`, group `host`):

| Way | Per call |
|---|---|
| Host: `getpid`, `getppid` on macOS | 81.7 ns (81.3 to 81.9), 81.5 ns (80.5 to 82.1) |
| `getpid`, answered by the sentry | 35 ns (34 to 37) |
| `hvc`, the host reads the arguments with `hv_vcpu_get_reg` | 819 ns (780 to 832); spike 1 measured 729 ns |
| `hvc`, the arguments in a mailbox in memory | 786 ns (765 to 821) |
| `hvc` with nothing to read | 793 ns (755 to 819) |
| A ring that a host thread polls, with no exit | 183 ns (143 to 216) |

- **The exit is the cost, not the reading of registers.**
- **Hypervisor.framework took no `hvc` for itself.** A call whose first argument looks like an SMCCC function ID reached the host every time. Another project reported that the framework answers such calls itself; on this macOS it did not.

**Memory** (`belljar-tuning-1-touch`, batch `20261209T145736-6af9`, 5 runs per cell). One byte is written per 16 KiB page over 64 MiB, by the guest, or by the host process on its own memory:

- **A first touch in the guest costs about 1.2 µs per 16 KiB page, against 0.73 µs on the host.** The figures:
  - 1.28 µs for memory the host never touched;
  - 1.18 µs for memory the host wrote first;
  - 1.14 µs for memory locked with `mlock`;
  - 0.73 µs on the host.

  A warm touch costs 6 to 7 ns in both.
- **A page is charged twice when the host touched it before the guest.** That is ampoule ADR 0071's rule, found again here: see the image below.
- **On the host, `MADV_FREE_REUSABLE` gives memory back** (233 µs per 64 MiB, to 0.03 MiB).
- **In the guest, no `madvise` gives back memory that the VM maps.** `MADV_FREE_REUSABLE`, `MADV_DONTNEED` and `MADV_FREE` all left its 64 MiB charged.
- **Memory leaves the guest only when the range leaves the VM:**

  | Way | Time per 64 MiB | Footprint after | Contents after |
  |---|---|---|---|
  | Unmap from the VM, `MADV_FREE_REUSABLE`, map again | 253 µs (230 to 552) | 0 | kept until the system takes the pages |
  | Unmap from the VM, `mmap` fresh memory over it, map again | 558 µs (451 to 873) | 0 | zero |

**An image** (`belljar-tuning-1-read`, batch `20261209T145739-8654`, 10 runs each). One byte is read per 4 KiB page of a 64 MiB file:

| Mapped as | Load | Footprint after the read | First read, per 4 KiB |
|---|---|---|---|
| Host: a private mapping of the file, in the host process | 0.40 ms | 0.03 MiB | 134 ns |
| A private mapping of the file, read-only in the guest | 0.26 ms | 0.45 MiB | 278 ns |
| A copy in anonymous memory | 6.2 ms | 128.5 MiB, or 64.5 MiB after remapping it onto itself | 319 ns |
| A shared mapping of the file | refused by `hv_vm_map` | | |

**A clone** (`belljar-tuning-1-clone`, batch `20261209T143821-9783`, 10 runs each). A 64 MiB clone of memory, of which the guest writes 16 MiB:

| Made with | Time to clone | Footprint after the writes | Warm write |
|---|---|---|---|
| A private mapping of a file holding the bytes | 0.35 ms | 16.45 MiB | 6 ns |
| `mach_vm_remap` with copy | 0.14 ms | 0.45 MiB | 284 ns |
| A full copy | 4.3 ms | 80.5 MiB | 5 ns |

`mach_vm_remap` makes the clone fastest, but the guest's writes to it keep faulting, and its footprint does not show the pages written. A test writes the same copy from the host alone, and there it is charged the 16 MiB. So the small figure comes from the VM, and is not a page macOS gives for nothing.

### What carboy's measurements add

carboy's ADR 0004 measured, on the same Mac, what the snapshot store's own time is in a read, and which choices of its format and interface change it; its figures and batches are there, and only the ones this estimate uses are named here. Put with the figures above, they say where the rest of a read's time is, and which of it is belljar's. Every figure is a median. The read is carboy's: 100,000 files of 64 bytes in 1,000 folders (`ws-100000`), listed and read to the end, which is 404,007 file calls. The host's own read takes 2,106 ms.

**The whole read in a world** is an estimate, not a measurement: carboy's time (carboy ADR 0004), plus the 404,007 calls at 35 ns (14.1 ms), plus the 2,760 pages of the 11 MB image at the guest's extra 144 ns a page (0.4 ms).

| carboy's lookup | carboy | Calls | Image mapping | A world's read | Against the host |
|---|---|---|---|---|---|
| Spike 0's | 23.4 ms | 14.1 ms | 0.4 ms | 37.9 ms | 56 times faster |
| Binary search by path | 19.3 ms | 14.1 ms | 0.4 ms | 33.8 ms | 62 times faster |
| A stored path index | 3.8 ms | 14.1 ms | 0.4 ms | **18.3 ms** | **115 times faster** |

- **The calls are now most of the time:** 14.1 of 18.3 ms. With a stored path index, carboy's share is a fifth, and the image's mapping a fiftieth.
- **A world's read takes about 45 ns for each call all in,** against about 5.2 µs for each of the host's. The 6.4 µs that carboy's ADR 0003 left for a transition is not the limit any more: the 35 ns is about a hundred and eightieth of it.
- **The count of calls is the program's.** A guest program is unmodified and makes `open`, `read`, `read` and `close` for each file. carboy measured fused calls (one call for a file, one for a folder with its files' bytes). They cut carboy's own time by nothing, but they save 300,000 calls, about 10 ms of 18, if the program can make them. An unmodified one cannot.
- **Large files are the copy.** From 64 KiB up, every way of finding a file costs the same, and a 1 MiB file is read at about 4.9 GB/s, the speed of copying it. On 1,000 files of 1 MiB the image took 215 ms against the host's 229 ms. A guest that mapped the file instead of reading it would copy nothing.

**What the two sets agree on:**

- The image is mapped privately and read-only, never copied: 0.45 MiB of footprint against 128.5 MiB, and its pages are shared through the page cache (decision 3).
- A table built in the guest is memory the world is charged. At 1,000,000 entries carboy's path index would be 8 MiB, and about 0.7 ms of first touches at 1.28 µs for each 16 KiB page (arithmetic). carboy stores it in the image, so a world maps it and pays neither.
- The read set is the world's, not the image's: the image is shared by every world and is never written.

### What a review of this ADR and carboy's ADR 0004 found

- **carboy's format reader has no stated home in the guest.** The sentry looks paths up in carboy's index, inside the guest, at the kernel's privilege and with no heap. Unless carboy's reading code runs there, belljar writes a second reader of carboy's format, and the format's logic is in two products.
- **When a read-set bit is set was belljar's choice,** "on open", in the first text of decision 8. What counts as a read (an open, a read, a `stat`, a lookup that finds nothing) decides whether a reuse or a refresh is sound, so it is carboy's.
- **A lookup that finds nothing was in no read set.** A build checks many paths that do not exist (compiler include paths, cargo's lookups). If a later run reuses a result while one of those paths has appeared, the result is wrong.
- **Entry numbers are the inode numbers a program sees.** git keeps each file's inode number in its index. If a refreshed image numbers its entries differently, git sees every file as changed and hashes them all again.
- **Toolchains look files up relative to a folder** (`openat` with a folder's descriptor). carboy's index hashes full paths, so the sentry would join the folder's path and the name in a buffer for each call.
- **A memory snapshot is not a layer.** Decision 6 keeps a world's memory in a file, and carboy's ADR 0004 makes a layer a file of 16 KiB extents that can be mapped privately. Both are page-aligned extents mapped privately into a clone, and neither ADR said who owns the format of a memory snapshot.
- **A spill makes the second charge.** A layer is written in guest memory and spilled to a file by carboy. The spill makes the host read guest pages, which decision 4 says brings a second charge.
- **A cold read costs five times a warm one.** carboy measured 19.6 ms cold against 3.8 ms warm for `ws-100000`.
- **A layer is written in the guest, but carboy's guest crate only read.** Copy-up, whiteouts and the layer's index would have been written by the sentry in carboy's format, and the spill had no stated protocol between carboy, which decides when, and belljar, which owns the memory. carboy's ADR 0004 now puts the layer's writer in the same crate (its decision 9).
- **Symlinks and `..` were left to each reader.** carboy's ADR 0004 now resolves a path within one image (its decision 13); a target outside the image is belljar's, which may hold several.
- **The misses in a read set had no memory and no overflow rule.** The crate allocates nothing, and a build makes thousands of misses.
- **The page alignment of large files is decided in carboy's step 1, before belljar's step 4** measured whether mapping them pays.
- **The program's last read set had no keeper,** for the read-ahead of decision 16.

### The second sitting

The first sitting left five choices to step 4 or to an open question. The same probe program, extended, measured them on the same Mac. None repeats a measurement of carboy's ADR 0004, which measured the snapshot store's own time on the host; these measure what the guest and the hypervisor add. Every run passed its own checks.

| Measurement | Batch | Runs | Decides |
|---|---|---|---|
| `belljar-tuning-1-floor` | `20261209T175445-3f4e` | 10 of 1,000,000 calls | How much of a call is the sentry's code (decision 8) |
| `belljar-tuning-1-ring` | `20261209T175455-6492` | 3 for each of 75 cells | The spin time, and what wakes a parked host thread (decision 2) |
| `belljar-tuning-1-free` | `20261209T175446-d016` | 10 for each of 6 cells | Zeroing against replacing a freed block, and when to give one back (decision 5) |
| `belljar-tuning-1-charge` | `20261209T175447-437f` | 10 for each of 8 cells | Whether the host's touch after the guest's makes the second charge, and what the remap costs (decision 4) |
| `belljar-tuning-1-files` | `20261209T175449-227d` | 10 for each of 4 cells | Decision 9's probe: files read against files mapped |

**The floor of a call.** An `svc` that the sentry answers with `eret` at its vector, with nothing saved and nothing checked, against `getpid` in the same run:

| | Per call |
|---|---|
| The loop with no call | 0.23 ns |
| `svc` and `eret` only | 30.0 ns (29.95 to 30.31) |
| `getpid`, answered by the sentry | 31.3 ns (31.2 to 31.6) |

- **The hardware's round trip is 96% of a call the sentry answers.** The sentry's own code costs 1.3 ns. The first sitting's 35 ns came from another loop in another run; in the same run the two differ by 1.3 ns.
- So no fast path in the sentry makes a call much cheaper. Only fewer calls would, and decision 10 keeps them the program's.

**A ring whose host thread parks.** The guest works for a fixed time between calls, the gap, and only the calls are timed. The host thread spins always, or parks after a spin time with no request; a guest that finds it parked makes an `hvc`, whose handler on the vCPU's thread wakes the poller and returns (wake), answers the call and then wakes the poller (inline), or answers the call and wakes the poller only if the previous `hvc` came within the spin time (lazy). Median of 3 runs of up to 100,000 calls; the time is the mean of a call, then the host thread's CPU time over its wall time:

| Host thread | Gap 0 | 1 µs | 10 µs | 100 µs | 1,000 µs |
|---|---|---|---|---|---|
| Spins always | 150 ns, 100% | 158 ns, 100% | 189 ns, 100% | 191 ns, 100% | 204 ns, 100% |
| Parks after 5 µs, wake | 156 ns, 100% | 160 ns, 100% | 5,159 ns, 45% | 6,499 ns, 7% | 9,282 ns, 1% |
| Parks after 5 µs, inline | 154 ns, 100% | 163 ns, 100% | 1,617 ns, 56% | 1,623 ns, 7% | 3,156 ns, 1% |
| **Parks after 5 µs, lazy** | **154 ns, 100%** | **162 ns, 100%** | **761 ns, 0%** | **1,058 ns, 0%** | **2,132 ns, 0%** |
| Parks after 50 µs, lazy | 152 ns, 100% | 158 ns, 100% | 189 ns, 100% | 1,058 ns, 0% | 2,143 ns, 0% |
| Parks at once, lazy | 744 ns, 0% | 734 ns, 0% | 759 ns, 0% | 1,071 ns, 0% | 2,148 ns, 0% |

- **Waking the host thread costs more than the `hvc` itself.** Woken for each call, a call to a parked thread costs 5 to 9 µs, or 1.3 to 3.3 µs when the `hvc` also answers it, and the thread then spins for its spin time after each call.
- **Lazy is the best way to park at every gap.** A parked call is answered on the vCPU's thread, at about an `hvc`, and the thread stays parked: 0% of a core.
- **The spin time decides who gets the ring.** Calls closer together than it keep the thread spinning, at 150 to 190 ns a call and a whole core; calls further apart pay 0.76 to 2.1 µs and no core. Between 5 and 50 µs only a guest that calls every 5 to 50 µs is affected: the longer spin time saves it about 0.6 µs a call, 11% of its time at a gap of 5 µs, 6% at 10 µs and 1% at 50 µs, for a whole core.
- **An `hvc` after a long gap costs more:** 761 ns after 10 µs of work, 2.1 µs after 1,000 µs, with half the calls over 1 µs. Why is not checked.

**Handing freed memory out again** (64 MiB, 4,096 pages of 16 KiB, written by the guest, then freed by the host one way, then handed out again by the guest). Time for each page after the free, and the whole cost per 64 MiB:

| Free | Then the guest | After, per page | Free | Whole, per 64 MiB | Contents after |
|---|---|---|---|---|---|
| Kept in the VM, warm | zeroes it with `dc zva` | 72 ns (70 to 76) | 0 | **0.30 ms** | zero |
| Unmap, `MADV_FREE_REUSABLE`, map again | zeroes it with `dc zva` | 958 ns (952 to 1,034) | 169 µs | **4.09 ms** | zero |
| Unmap, fresh memory, map again | writes it, already zero | 1,126 ns (1,055 to 1,161) | 297 µs | 4.91 ms | zero |
| Unmap, `MADV_FREE_REUSABLE`, map again | writes it, not zeroed | 925 ns (900 to 976) | 176 µs | 3.96 ms | old data |

- **Zeroing after `MADV_FREE_REUSABLE` beats fresh memory by 17%** (4.09 against 4.91 ms). The zeroing itself adds 33 ns a page to the fault that both pay. Decision 5's default stands, and its fallback is not needed.
- **Memory given back costs about 1 µs a page when it is used again,** whichever way it was given back, against 72 ns to zero a page kept warm: 14 times as much. Both footprints are 0 after the free and 64 MiB after the reuse.

**The host's touch of guest pages the guest has already written** (64 MiB, 4,096 pages of 16 KiB). The host reads a byte of each page, writes one, or `pread`s a 64 MiB file into the range, as a boundary call does; with the remap, it then maps the range onto itself (ampoule ADR 0071):

| Host | Its touch | Footprint after it | Remap | Footprint after the remap | Guest's next read, per page |
|---|---|---|---|---|---|
| Nothing | | 64.0 MiB | 15 µs, with no touch | 64.0 MiB | 6.1 ns |
| Reads each page | 1.99 ms | **128.1 MiB** | 136 µs | **64.0 MiB** | 5.9 ns |
| Writes each page | 2.02 ms | **128.1 MiB** | 138 µs | **64.0 MiB** | 6.1 ns |
| `pread`s a file into the range | 5.58 ms | **128.1 MiB** | 310 µs | **64.0 MiB** | 7.8 ns |

- **The second charge comes from any touch of the host, after the guest's too,** and a read makes it as a write does. The first sitting had found it only when the host touched first.
- **The remap takes it away in about 136 µs per 64 MiB, and the guest does not fault again:** its next read costs 6 ns a page, a warm read.
- The host's own first touch of a guest page costs about 490 ns. A boundary call pays that whatever the remap does.

**Decision 9's probe** (1,000 files of 1 MiB, at page boundaries in a 1000 MiB image file, read whole twice; the same four-word sum in each). The guest copies each file into a buffer and sums it, as after a `read`, or sums it where the image is mapped; the host process does the same with `pread` and with its own private mapping:

| | First pass | Warm pass | Footprint |
|---|---|---|---|
| Host, `pread` | 56.7 ms (56.6 to 58.5) | 56.4 ms (56.1 to 56.5) | 1.02 MiB |
| Host, mapped | 57.6 ms (57.1 to 57.9) | 21.9 ms (21.8 to 22.1) | 0.52 MiB |
| Guest, copied as by `read` | 114.4 ms (113.8 to 115.3) | 38.3 ms (38.2 to 38.5) | 1.92 MiB |
| Guest, mapped | 98.4 ms (98.0 to 99.6) | 22.1 ms (22.0 to 22.1) | 0.91 MiB |

- **The mapping takes 0.86 of the read's time on the first pass, and 0.58 warm.** Decision 9's bar was at most half, so it is not met, on either pass. The program here reads every byte; one that reads only part of each file gains no more (the third sitting).
- **Warm, the guest's mapped read equals the host's** (22.1 against 21.9 ms), and its copied read is faster than the host's `pread` (38.3 against 56.4 ms), which crosses into the kernel for each file.
- **The first pass is where the guest is slower:** the hypervisor maps the image's pages, 41 ms per 1000 MiB more than the host, about 0.64 µs per 16 KiB page.
- **The footprint is what the mapping saves.** Both ways here reuse a 1 MiB buffer or nothing. But a guest that maps a file, as `rustc` maps its libraries and `git` its packs, gets either the image's pages, charged nothing, or a copy in its own memory, charged in full: the first sitting's copy of a 64 MiB image was charged 64.5 MiB at best.

### The third sitting

The second sitting left five open questions that a probe could answer before step 4: whether a pool's processes can be started ahead, what a pool costs per world, many worlds mapping one image, a guest that maps part of a file, and the warm reserve of decision 5. The tuning probe gained four probes, each with a test, and four specs, recorded on 2026-12-09 on the same Mac. Every spec has ten runs a cell after one warm-up, interleaved, and every run passed its own checks: the sums of what was read, and the zero of every page handed out again.

| Measurement | Batch | Runs | Decides |
|---|---|---|---|
| `belljar-tuning-1-pool` | `20261209T230118-8362` | 10 for each of 3 cells | A pool of started processes: a world's time, and a process's cost (decision 1) |
| `belljar-tuning-1-share` | `20261209T230119-905a` | 10 for each of 6 cells | Many worlds as processes mapping one image (decision 3) |
| `belljar-tuning-1-part` | `20261209T230128-4edc` | 10 for each of 16 cells | Part of each file read or mapped (decision 9) |
| `belljar-tuning-1-reserve` | `20261209T230109-769d` | 10 for each of 6 cells | The warm reserve (decision 5) |

**A pool of started processes.** K processes each make their VM and wait. Then 200 worlds run through them in turn, each a round trip over a pipe to a kept VM that is reset:

| Processes | Until all are ready | First world | A world, median | Footprint of a waiting process | Tree footprint of the pool |
|---|---|---|---|---|---|
| 1 | 5.3 ms (5.0 to 9.2) | 34 µs | 5.8 µs (5.3 to 11.6) | 1.94 MiB | 3.8 MiB |
| 4 | 12.5 ms (11.9 to 16.9) | 37 µs | 6.5 µs (6.0 to 8.2) | 1.94 MiB | 9.8 MiB |
| 16 | 42.9 ms (40.8 to 44.8) | 44 µs | 7.4 µs (7.0 to 10.2) | 1.94 MiB | 32.4 MiB |

- **A pool's processes can be started ahead.** A process's start, about 5 ms, is paid before a world arrives. A world in a waiting process then takes 5.8 µs, pipe included, against 6.0 ms in a new process: about a thousand times less. That is well under the 1.1 to 1.3 ms first expected, because the VM is already made and only reset. The pool needs no clone to give this.
- **A pool costs about 2 MiB of footprint per world** (1.94 MiB waiting, 2.13 MiB after a world). Sixteen processes hold a tree of 32.4 MiB.

**Many worlds as processes mapping one image.** K processes, each its own VM, map the same 64 MiB image file privately, read it all, and hold it until all have. The control gives each process a private copy:

| Processes | Mapped from the file: per process | Total | A private copy: per process | Total |
|---|---|---|---|---|
| 1 | 0.47 MiB | 0.47 MiB | 128.5 MiB | 128.5 MiB |
| 4 | 0.47 MiB | 1.88 MiB | 128.5 MiB | 513.9 MiB |
| 8 | 0.47 MiB | 3.75 MiB | 128.5 MiB | 1,027.9 MiB |

- **An image is not charged to the worlds that map it,** however many there are. A private copy is charged twice its size to each process, so eight copies cost a gigabyte.
- **A first read is a little slower when many read at once:** 268 ns a page for one process, 327 ns for four, 358 ns for eight.
- **The sharing of the physical pages is not measured.** The pages of a file mapped privately and only read are the page cache's, so the system holds one copy; that follows from how macOS maps files. An attempt to read it from the system's free pages failed its control, because a gigabyte of private copies did not move that count either.

**Part of each file.** Decision 9's probe reads only the first part of each of the 1,000 files. Mapping time over read time:

| Part of each file | First pass, map / read | Warm, map / read | Guest map against the host's map, first pass |
|---|---|---|---|
| 16 KiB | 1.73 / 1.89 ms = 0.92 | 0.54 / 0.76 ms = 0.71 | 1.6× slower |
| 64 KiB | 6.44 / 7.91 ms = 0.81 | 1.68 / 2.84 ms = 0.59 | 1.6× slower |
| 256 KiB | 26.1 / 30.6 ms = 0.85 | 5.82 / 10.29 ms = 0.57 | 1.6× slower |
| 1 MiB, the whole file | 104.2 / 118.6 ms = 0.88 | 22.2 / 38.1 ms = 0.58 | 1.7× slower |

- **A mapping does not gain more on part of a file.** The ratio is the same as for the whole file, or worse for the smallest part, so the bar of at most half is met at no size.
- **Warm, the guest's map is as fast as the host's** at every size.
- The read is the probe's copy, as in the second sitting. A real `read` also pays a crossing, about 0.2 ms for 1,000 files at 183 ns each. That moves the 16 KiB ratio from 0.92 to about 0.84, and the larger parts by less.

**The warm reserve.** A guest frees and allocates 64 MiB in a loop, 50 times, zeroing each page with `dc zva` before use. After each loop the host gives back what is above the reserve, which stays mapped:

| Reserve | A loop | Giving back | Footprint between loops |
|---|---|---|---|
| 0 MiB | 4.02 ms (4.01 to 4.13) | 159 µs | 0.44 MiB |
| 8 MiB | 3.56 ms | 138 µs | 8.44 MiB |
| 16 MiB | 3.10 ms | 119 µs | 16.44 MiB |
| 32 MiB | 2.17 ms | 77 µs | 32.45 MiB |
| 48 MiB | 1.25 ms | 38 µs | 48.45 MiB |
| 64 MiB, all kept | 0.33 ms (0.33 to 0.34) | none | 64.48 MiB |

- **The cost is a straight line.** Every MiB given back costs 58 µs each time it is used again, about 0.9 µs a 16 KiB page, as the second sitting found. Every MiB kept costs 1 MiB of footprint. The line has no knee, so the reserve's size is a choice between footprint and time, made from this rate.
- **How long a block stays free before it is given back** depends on how often a program reuses memory, and is not a figure of this probe.

### The fourth sitting

The questions left open after the third sitting needed real programs, not probes. Four workloads ran in a Linux container (Docker on the same Mac, Linux aarch64), each traced with `strace -f` and read by the organisation's `fsworkload` tool (`calls` and `memory`), and each timed again untraced. The workloads and specs are in the organisation's `measurements/belljar/workloads`. Every run passed, and the counts are the same in every run of a workload.

| Measurement | Batch | Runs | Decides |
|---|---|---|---|
| `belljar-workloads-time` | `20261209T232309-2799` | 5 for each of 4 workloads, after one warm-up | Each program's own time, untraced |
| `belljar-workloads-calls` | `20261209T232441-da2c` | 3 for each of 4 workloads | The calls a shim for fused calls would save (decision 10) |
| `belljar-workloads-memory` | `20261209T232750-0a24` | 3 for each of 4 workloads | How soon freed memory is taken again, and what a reserve keeps (decision 5) |

The workloads: `git status` and `rg -c fn .` on a clone of a Rust product's repository, `cargo build --release` of a small crate with no dependencies, and `find . -type f | xargs cat` over the 100,000 files of `ws-100000`, the read-everything case.

**Fused calls.** A run a shim could fuse is an `open` that succeeds, then only reads, stats of that descriptor, `lseek` and `fadvise64`, then its `close`. The time saved is each saved call at about 45 ns, decision 8's estimate for a file call answered from the image's tables (18.3 ms for 404,007 calls):

| Workload | Calls | File calls | Fusable runs | Calls saved | Time saved | The program's time, untraced |
|---|---|---|---|---|---|---|
| `git status` | 1,026 | 865 | 126 | 282 | 13 µs | 3 ms (2 to 3), 0.4% |
| `rg` | 1,385 | 880 | 104 | 409 | 18 µs | 3 ms (3 to 4), 0.6% |
| `cargo build` | 27,157 | 17,171 | 265 | 1,032 | 46 µs | 451 ms (443 to 459), 0.01% |
| `cat` of 100,000 files | 916,780 | 510,740 | 100,037 | 500,097 | 22.6 ms | about half of its calls' time |

- **A shim saves under 1% of a real program's time.** Only a program that does nothing but read small files gains much, as the first estimate of about 10 ms of 18 said.
- `cat`'s time in the container, 13.2 s, is Docker's sharing of a folder of the Mac, not the program's, so it is not compared.

**Memory freed and taken again.** The replay follows each address space's anonymous mappings: what is mapped, freed, and mapped again over memory freed before, newest first, and after how long. A reserve keeps freed memory up to its size; what is taken again beyond it faults in again. The delays are measured under `strace`, which made the build 5.6 times slower (2,540 ms against 451), so they are upper bounds:

| Workload | Mapped | Peak live | Taken again | Delay p50 / p90 / p99 | Faults in again with a reserve of 16 / 64 / 256 MiB |
|---|---|---|---|---|---|
| `git status` | 1.2 MiB | 1.2 MiB | 0 | none | 0 / 0 / 0 |
| `rg` | 27.9 MiB | 27.7 MiB | 0.2 MiB | 2.5 / 2.5 / 2.8 ms | 0 / 0 / 0 |
| `cargo build` | 756 MiB | 424 MiB | 332 MiB | 94 / 244 / 1,203 ms | 236 / 144 / 0 MiB |
| `cat` of 100,000 files | 12.97 GiB | 1.4 MiB | 12.97 GiB | 0.28 / 0.34 / 0.72 ms | 0 / 0 / 0 |

- **Small programs take back little or nothing;** what they free goes at their end.
- **A loop of small buffers is taken again within a millisecond.** `cat` maps and frees a 136 KiB buffer for each file; any reserve keeps it all.
- **A build takes memory back across its processes,** from one `rustc` to the next, after tens to hundreds of milliseconds. With the chosen reserve of 64 MiB, 144 MiB faults in again, about 8.4 ms at the third sitting's 58 µs a MiB: 1.9% of the build's 451 ms. A reserve of 16 MiB costs 13.7 ms (3.0%); one of 256 MiB costs nothing more and holds four times the footprint.
- **The trace sees `mmap` and `munmap`, not `malloc`'s reuse inside a mapping.** Memory a process's allocator keeps for itself never reaches the sentry, so the replay counts only what a world's sentry would see.

## Decision

Decisions 1 to 16 were approved for implementation, with the second sitting's changes to 2, 4, 5 and 9. The third sitting's changes to 1, 3, 5 and 9, the fourth sitting's to 5 and 10, and the owner's choices in 5 and 6 were approved on 2026-12-10. The alternatives named under each are rejected unless it says otherwise.

### What is implemented

These improvements are recommended for implementation, each in the step of [ADR 0001](0001-belljar-product.md) that builds its part, and in the phase of the organisation's ADR 0003 (the ideal sandbox as products) that holds that step:

- **Phase 2, the foundations:** belljar's steps 2 and 3, and carboy's steps 1 to 5, which give the image and the `no_std` crate that belljar links.
- **Phase 3, a program runs:** belljar's steps 4 to 6. Every improvement on the guest's path is built here.
- **Phase 5, swarms and the default:** belljar's steps 7 and 8, the clone and the pool.
- **Phase 6, the other systems:** these decisions are for the Hypervisor.framework adapter. The KVM and WHP adapters measure their own memory and crossings there, and keep what holds.

| Improvement | Decisions | Step | Phase | Measured gain |
|---|---|---|---|---|
| A world is a reset of a kept VM | 1 | 4 | 3 | 1.2 µs against 72 µs for a new VM, 60× |
| Crossings through a ring, whose host thread spins 5 µs, then parks; a parked call answered on the vCPU's thread, which wakes the thread only in a burst | 2 | 4 | 3 | In a burst 183 ns against spike 1's 729 ns, 4.0× (150 to 190 ns in the second sitting); between bursts 0% of a core, at 0.76 to 2.1 µs a call |
| An image mapped from its file, privately, never copied, and shared by every world that maps it | 3 | 4 | 3 | 2.4× over a first pass; 0.45 MiB of footprint against 128.5 MiB; 0.47 MiB a world however many map it, against 128.5 MiB a world for a copy |
| A program loaded by mapping its file; every range the host touched remapped onto itself, in batches | 4 | 4 | 3 | 64 MiB less for each 64 MiB the host touches, in 136 µs |
| Freed memory kept warm up to a reserve of 64 MiB, and given back above it in 2 MiB blocks with `MADV_FREE_REUSABLE` after 250 ms free; all of it given back when the world is idle or ends; the sentry zeroes a page it hands out | 5 | 4 | 3 | a 64 MiB loop: 0.33 ms kept warm against 4.02 ms given back each time; 58 µs per MiB reused against 1 MiB held; a build faults in again 1.9% of its time |
| The sentry's allocator fills whole 16 KiB pages and reuses warm memory | 7 | 4 | 3 | avoids 1.2 µs a page of first touch |
| A file call answered from the image's tables, allocating nothing | 8 | 4 | 3 | the whole read of `ws-100000` estimated at 18.3 ms, against the host's 2,106 ms |
| carboy's `no_std` crate reads the image and writes the layer in the sentry | 11 | 4 (reading), 5 (writing) | 3; carboy's crate in 2 | one reader of carboy's format |
| A spilled range of a layer mapped back as clean file pages | 15 | 4 | 3 | to be measured in step 4 (decision 15) |
| A guest's `mmap` of an image file points at the image's pages | 9 | 5 | 3 | footprint: under 1 MiB against the file's size for a copy; 0.57 to 0.71 of a read's time warm, for a whole file or a part |
| carboy decides what a read is; every access reported, misses included | 12 | 5 | 3 | a reuse that relied on a missing path is checked |
| `openat` relative to a folder, resolved by carboy | 13 | 5 | 3 | no copy of a path for each call |
| The same inode number across a refresh | 14 | 5 | 3 | `git status` hashes one file, not 100,000 (step 5) |
| A pool of processes started ahead, each with its VM made and waiting; a world runs in a waiting process | 1 | 7 | 5 | 5.8 µs a world against 6.0 ms in a new process, about 1,000×; about 2 MiB of footprint a process |
| A clone maps a memory snapshot, kept in carboy's file of extents, privately | 6 | 7 | 5 | 0.35 ms against 4.3 ms; charged 16.45 MiB against 80.5 MiB |
| A pooled world starts with its last read set in the page cache | 16 | 7 | 5 | built if step 7 shows a gain of 5 ms or more |

### Not implemented now

| Improvement | Why not now | When to take it up |
|---|---|---|
| A host thread for the ring that waits with `wfe` on the ring's cache line, not spinning | Not measured; it saves power, not a core, since the thread stays scheduled | If an idle world's spinning shows in a measurement of power |

### Not recommended

- **Replacing a freed block with fresh memory.** 4.91 ms per 64 MiB against 4.09 for `MADV_FREE_REUSABLE` and zeroing (second sitting). Decision 5's fallback is dropped.
- **Giving memory back as soon as a block is free.** Using it again costs about 1 µs a page, 14 times the zeroing of a warm page.
- **A parked host thread woken by the vCPU's thread for every call.** 5 to 9 µs a call, or 1.3 to 3.3 µs when the `hvc` also answers, and up to 56% of a core spent spinning after each wake (second sitting).
- **A host thread that always spins.** A whole core for each world, however rarely it calls.
- **A spin time of 50 µs or more.** It saves a guest that calls every 5 to 50 µs between 11% and 1% of its time, for a whole core.
- **A faster dispatch in the sentry as a gain of its own.** The sentry's code is 1.3 ns of a 31.3 ns call. Decision 8 still dispatches a file call first, because it costs nothing.
- **Accepting the second charge for pages the guest touched first.** Any touch of the host makes it, and the remap removes it in 136 µs per 64 MiB.
- **A private copy of an image for each world.** It charges each world twice the image's size: eight worlds with a 64 MiB image cost 1,028 MiB, against 3.75 MiB mapped (third sitting).
- **A guest-side shim for fused calls** (decision 10). It saves under 1% of the time of `git status`, `rg` and a build, and ties a program to belljar; only a program that does nothing but read small files gains about half (fourth sitting).
- **Several worlds in one VM.** The hardware would no longer separate worlds, and a pool costs only about 2 MiB of footprint a world (third sitting). The owner closed the question on 2026-12-10: one VM for each world.
- **A guest's `mmap` of an image file as a speed gain.** Mapping does not halve a read's time for a whole file or for any part of one (third sitting); decision 9 rests on the footprint alone.

### The decisions

1. **A world is a reset of a kept VM.** The Hypervisor.framework adapter keeps its VM and vCPU after a world ends. The next world loads its memory and resets the vCPU: 1.2 µs, against 72 µs for a new VM in a process that has one, and 719 µs for the first VM of a process. Hypervisor.framework allows one VM per process, so worlds that run at the same time need a process each. A pool of processes started ahead gives them, each with its VM made and waiting, built in step 7. The pool removes the process's start of 4.7 ms (linked with the framework) from each world, which is most of a world's start (see the start in [What was measured](#what-was-measured)). Measured in the third sitting: a world in a waiting process takes 5.8 µs, the round trip over a pipe included, and the first world in a process 34 µs. A process costs about 2 MiB of footprint, and needs no clone to be started.
2. **Crossings to the host go through a ring.** The sentry writes the call into a ring in shared memory, and a host thread polls it and answers: 183 ns, against 729 ns for spike 1's `hvc`.
   - The host thread spins for 5 µs with no request, then parks, so an idle world costs no core ([ADR 0001](0001-belljar-product.md)).
   - A guest that finds it parked makes an `hvc`. The vCPU's thread answers that call itself, and wakes the host thread only when the previous such `hvc` came within the spin time, so a burst of calls goes back to the ring and a lone call costs no wake (second sitting: 0.76 to 2.1 µs a call, and 0% of a core, against 1.3 to 9 µs when every call wakes the thread).
   - The 5 µs was chosen on a guest that waits a fixed time between calls. Step 4 checks it on a real program; it is a constant of the adapter, not a setting.
   - `hvc` stays for a call that must wait, and for a fault.
3. **An image is mapped from its file, privately, and never copied.** A carboy image is mapped with `mmap` (`MAP_PRIVATE`), and the guest gets it read-only through its page tables and the hypervisor's mapping.
   - A load and a first pass over 64 MiB take about 4.8 ms, against about 11.4 ms for a copy: 2.4×.
   - Reading it costs 0.45 MiB of footprint, against 128.5 MiB.
   - Its pages are shared, through the page cache, by every world that maps it. Eight worlds that map one 64 MiB image are charged 0.47 MiB each, as one is, against 128.5 MiB each for a copy (third sitting).
   - A shared mapping is refused by the hypervisor, so it is not an option.
4. **The host does not touch a page of guest memory before the guest has.**
   - belljar loads a program by mapping its file, as for an image.
   - A boundary call that makes the host read or write guest pages, such as a `write` to a host port, makes the second charge, even on pages the guest touched first: a read of 64 MiB by the host took the footprint from 64 to 128 MiB (second sitting). The adapter therefore remaps the ranges such calls touched onto themselves, in batches, as ampoule ADR 0071 does: 136 µs per 64 MiB brings the footprint back to 64 MiB, and the guest does not fault on those pages again.
5. **Freed memory leaves the VM in 2 MiB blocks, when it stays free.** The sentry gathers freed pages. When a whole 2 MiB block is free, the adapter unmaps it from the VM, marks it `MADV_FREE_REUSABLE`, and maps it again: 253 µs per 64 MiB, to a footprint of 0.
   - The contents may remain until the system takes the pages, so the sentry zeroes a page with `dc zva` when it hands it out again, as Linux requires of fresh memory. Measured in the second sitting: a freed 64 MiB handed out again costs 4.09 ms this way, against 4.91 ms for a block replaced with fresh memory, so the block is never replaced.
   - **A freed block stays warm until it has stayed free.** A page given back costs about 1 µs when it is used again, 14 times the 72 ns of zeroing a warm page. So the sentry keeps freed blocks for its own allocations, and gives back the blocks a world does not reuse: those above a warm reserve, and all of them when the world is idle or ends.
   - **The reserve's rate is measured** (third sitting, on a program that frees and allocates 64 MiB in a loop): each MiB given back costs 58 µs each time it is used again, and each MiB kept costs 1 MiB of footprint, in a straight line with no knee. Step 4's bar of at most 1 ms per 64 MiB loop needs a reserve of about 52 MiB of the 64. **The owner chose a reserve of 64 MiB for each world** on 2026-12-10, so that loop runs warm (0.33 ms), and all of it is given back when the world is idle or ends.
   - **A block above the reserve is given back after it has stayed free for 250 ms** (fourth sitting). Real programs take memory back within 3 ms inside a process, and a build takes it back across its processes after 94 ms at the median and 244 ms at p90, measured under `strace`, which slows it 5.6 times, so 250 ms covers nearly all of it untraced. With the 64 MiB reserve, what a build still faults in again costs about 1.9% of its time. Step 4 checks the hold time on the same build in a world.
6. **A clone maps a snapshot of the world's memory from a file, privately** (step 7). It takes 0.35 ms per 64 MiB, against 4.3 ms for a full copy, and is charged exactly the pages it writes (16.45 MiB, against 80.5). Its writes run at full speed after the first. **carboy keeps the snapshot in its file of extents, with a digest; belljar owns what is in it** (the owner, 2026-12-10). carboy stores and names the bytes as it does a layer's, and knows nothing of a VM: the registers, the memory map and the meaning of each range are belljar's.
7. **The sentry's allocator fills whole 16 KiB host pages, and a kept VM keeps its warm memory.** A first touch costs about 1.2 µs per host page whatever is done before it, so a world that touches 1 GiB of new memory pays about 77 ms. Reusing warm memory is the only way around it.
8. **The sentry answers a file call on an image from the image's tables, and allocates nothing for it.**
   - A file descriptor is a slot in a table of fixed size, holding an entry number and an offset.
   - A path is read in place from the guest's memory, and found in carboy's stored path index.
   - `getdents` returns entry numbers as the inode numbers. They are the image's, as [ADR 0001](0001-belljar-product.md) says, and stay the same across a refresh (decision 14).
   - The read set is a bitmap in the world's own memory, with a bit for each entry. carboy defines its type, and when a bit is set (decision 12).
   - A file call is dispatched before the checks the probes' sentry makes for other calls (about 3 ns, note 2).
9. **A guest's `mmap` of a file of an image points the guest's page tables at the image's pages,** read-only or private, with no copy. It is built in step 5, where `mmap` is added.
   - **The probe ran, and the speed criterion is not met.** On 1,000 files of 1 MiB read whole, the mapping took 0.86 of the read's time on the first pass and 0.58 warm, against a bar of at most half (second sitting). Reading only part of each file, 16 KiB to 256 KiB, does not change it: 0.81 to 0.92 on the first pass and 0.57 to 0.71 warm (third sitting).
   - **It is recommended for memory instead, and the owner decides.** A guest's `mmap` of an image file is either the image's pages, charged nothing (0.91 MiB for 1000 MiB of files), or a copy in the world's memory, charged in full. Programs map large files (`rustc` its libraries, `git` its packs), so a copy charges a world their size, against expectation 3 of the organisation's ADR 0003. The criterion becomes: a guest's `mmap` of 1000 MiB of image files adds under 2 MiB of footprint, and its warm read takes no longer than the copy's.
   - **Files of 16 KiB or more must start on a page boundary in carboy's image,** for this mapping to need no copy. carboy's step 1 decides it (carboy's ADR 0004, open questions); belljar asks for it.
10. **No fused call is offered to a guest.** No guest-side shim makes `open`, `read` and `close` one call, and no `getdents` returns bytes. It ties a program to belljar, and saves under 1% of the time of `git status` (0.4%), `rg` (0.6%) and a build (0.01%); only a program that does nothing but read small files saves about half (fourth sitting).
11. **The sentry uses carboy's own code to read an image and write a layer, with no copy of either format in belljar.** carboy's core crate is `no_std`, with no allocation and no call to the host (carboy's ADR 0004, decision 9). The sentry links it, and holds no code that knows carboy's formats.
   - It gives the crate the memory for a layer's pages and for a read set's buffer of misses, from the world's memory.
   - carboy decides when a range is spilled, and names it; the adapter has `carboy-fs` write it on the host, then maps it back (decision 15).
   - The adapter has `carboy-fs` check an image once, on the host, before mapping it into a guest. The crate never panics, so a fault in an image is an error the sentry turns into `EIO`, never a stop of the sentry.
12. **carboy decides what a read is; belljar reports every access.** The sentry calls carboy's read set for each open, read, `stat` and lookup, and carboy sets the bits it defines. Among those it records a lookup that finds nothing, with the path's hash, so a reuse that relied on a path's absence can be checked (carboy's ADR 0004, decision 10). belljar sizes the buffer for those misses, and reports a read set marked incomplete as it is, in a world's result; it never reports it as complete.
13. **A lookup relative to a folder hashes only the name, and carboy resolves it.** carboy's path hash can continue from a saved state (carboy's ADR 0004, decision 11). A folder's descriptor slot holds its entry number and the hash state of its path, and `openat` hands both and the name to carboy, which follows `.`, `..` and symlinks within the image (carboy's ADR 0004, decision 13). The sentry decides only what carboy leaves to it: a symlink whose target leaves the image, which it resolves against the world's other zones, and the Linux error for each outcome (`ENOENT`, `ELOOP`, `ENOTDIR`).
14. **A program sees the same inode number for an unchanged file after a refresh.** carboy keeps an unchanged path's entry number across a refresh of an image (carboy's ADR 0004, decision 12), and the sentry gives it as the inode number. Measured in step 5: after a refresh that changed one file of `ws-100000`, `git status` hashes one file, not 100,000.
15. **A spilled range of a layer becomes clean file pages.** After carboy spills a range of a layer to its file, the adapter takes that range out of the VM and maps the spilled file there privately (decisions 5 and 3). The data written stays readable, and costs no footprint of its own and no second charge. Measured in step 4, with the probes' two halves (freeing 64 MiB in 253 µs; a file mapping, 0.45 MiB of footprint): it is built if a spilled 64 MiB range costs under 1 MiB of footprint after it, and is read back at the speed of a mapped image.
16. **A world from a pool starts with the image's read set in the page cache.** Before a pooled world runs a program, the adapter asks the host to read ahead the parts of the image in a read set its caller gives, such as that program's last one, through the file, not a mapping, so nothing is charged twice. carboy turns the read set into byte ranges (carboy's ADR 0004, decision 10). belljar keeps no read set between runs: a world returns its read set, and the caller keeps it. Measured in step 7: it is built if the first cold read of `ws-100000` falls from about 19.6 ms toward the warm 3.8 ms.

The format of a world's memory snapshot (decision 6) is belljar's. If carboy offers a file of page-aligned extents with a digest, a memory snapshot is kept in it, so a clone maps its memory and its layer the same way. carboy's ADR 0004 holds that as an open question.

### What this adds to the plan of ADR 0001

| Step | Phase | Added to "done when" |
|---|---|---|
| Before carboy's step 1 | 2 | Done: the probe of decision 9 is recorded (second sitting, batch `20261209T175449-227d`) |
| 4, static programs over an image | 3 | The image is mapped from its file, and the guest's read of a 64 MiB image adds under 1 MiB of footprint. Eight worlds reading one image add under 1 MiB each for it. A crossing through the ring has a median under 300 ns, in a burst. A call to a parked host thread, answered on the vCPU's thread, has a median under 2.5 µs, and a world that calls less often than the spin time costs its host thread under 1% of a core. A freed 2 MiB block brings the footprint back down within 1 MiB. A page handed out again after a free reads as zero. A program that frees and allocates 64 MiB in a loop pays no more than 1 ms per loop for it, so its blocks stay warm. After a boundary call that touched 64 MiB of guest pages, and its remap, the footprint is within 1 MiB of what it was. An idle world's host thread is parked. The table of gains above is measured again on the real crates. The whole read of `ws-100000` in a world has a median of at most 20 ms (18.3 ms estimated), and so at most 50 ns for each call. The read of `ws-1m` is within 1.25 times the host's. A read of `ws-1m` by `read` and by a mapping is recorded. The sentry links carboy's core crate, reads the image and writes the layer with it, and holds no code of its own for either format. A damaged image is refused on the host before it is mapped. A spilled range is mapped back, and reads the same bytes. A spilled 64 MiB range costs under 1 MiB of footprint (decision 15) |
| 5, `git` and `cargo build` | 3 | A guest's `mmap` of an image file copies nothing: mapping 1000 MiB of image files adds under 2 MiB of footprint, and a warm read of them takes no longer than with `read` (decision 9). `openat` relative to a folder makes no copy of the path (decision 13). After a refresh that changed one file, `git status` hashes one file (decision 14). A lookup that found nothing is in the read set, and a full buffer of misses gives a read set marked incomplete (decision 12). A symlink to another zone is followed, and one that loops gives `ELOOP` (decision 13) |
| 7, clone | 5 | A clone of 64 MiB is made in under 1 ms, and is charged within 1 MiB of what it writes. A pool of kept processes gives a world in under 10 µs, and a waiting process costs under 3 MiB of footprint. A pooled world's first cold read of `ws-100000` is recorded with and without the read-ahead (decision 16) |

## Consequences

**Positive**
- Starting a world is near 1 µs in a kept process, and 5.8 µs through a pool of waiting processes, so a world for each tool call is cheap.
- A crossing to the host costs a quarter of spike 1's, without an exit (a round trip with a polling thread, note 3).
- An image costs a world no memory of its own, as on the host, and every world shares its pages: eight worlds pay 0.47 MiB each for one image.
- Memory a guest frees goes back to the system, as on the host. ADR 0001 claimed it, and this shows how.
- A clone is charged only what it writes.

- The read of the 100,000 small files in a world is estimated at 18 ms, against the host's 2,106 ms, with no guest shim. The sentry's fast path is small: a table of slots, a hash lookup and a copy.
- A guest's `mmap` of an image file costs no copy and no footprint, and its warm read equals the host's mapped read (decision 9).
- The read set costs no shared memory and no write to an image.
- carboy's format is read by one piece of code, in the guest and on the host alike.
- A reuse that rests on a path's absence is checked, not assumed.
- git and other tools that keep inode numbers do not redo their work after a refresh.
- Written data that has been spilled stops costing a world memory.

- A boundary call no longer leaves a world charged twice, for pages the guest touched first or not, for 136 µs per 64 MiB.
- A world that frees and allocates again keeps its memory warm, and a world that frees for good gives it back.
- An idle world's host thread is parked, and a world that calls rarely pays an `hvc`, not a spinning core.

**Negative**
- A host thread for each world's ring, and a spin time to tune.
- A pool of processes, and the work of keeping it.
- The sentry zeroes pages that it hands out again.
- The adapter keeps track of which ranges the host touched, and remaps them.
- The guest stays slower than the host at what the hypervisor does for each page: a first touch (1.7×), and a first read of an image page (2.1× per page, 1.8× over the image). A crossing to the host also stays 2.2× slower than a host system call.
- The figures come from probes, not from belljar's crates. Step 4 measures them again in the real code.

- The whole-read estimate is arithmetic from two sets of probes, and step 4 may not find 18 ms.
- A guest's `mmap` of an image file needs page-table work in the sentry. carboy's files of 16 KiB or more must start on a page boundary for it (carboy's open question, its step 1).
- A program that reads a great many small files stays at about 31 ns a call, 30 of them the hardware's `svc` and `eret` (second sitting), which no format changes.
- belljar depends on a carboy crate built for a guest: `no_std`, no allocation, and a hash with a state that can be saved. It gives that crate the memory for a layer's pages and a read set's misses, and follows its protocol for a spill.
- A world's result carries its read set, which may be marked incomplete, and the caller keeps it.
- The read set grows by the lookups that find nothing, which a build makes by the thousand.
- Keeping entry numbers across a refresh constrains carboy's pack.

- Decision 9 is recommended against its own speed criterion, which failed; it rests on the footprint instead, and the owner decides.
- A world holds a warm reserve of 64 MiB while it runs, and gives back a block above it after 250 ms free. A build then faults in again about 1.9% of its time (fourth sitting).
- A pool holds about 2 MiB of footprint for each waiting process.
- A call to a parked host thread costs about an `hvc`, several times a call through a spinning ring.
- The ring's spin time was chosen on a guest that waits a fixed time between calls, not on a real program; step 4 checks it on one.

## Alternatives considered

- **For 1, one process and one VM for each world.** Simpler, but each world pays a process (4.7 ms, linked with the framework) and its first VM (719 µs). Rejected.
- **For 1, a pool built only with clone.** Not needed: processes started ahead give a world in 5.8 µs (third sitting). Clone stays for snapshots (decision 6).
- **For 3, reading the sharing of an image's pages from the system's free pages.** Rejected as a measure: a gigabyte of private copies did not move the count, so it cannot show sharing (third sitting).
- **For 2, an `hvc` for every crossing.** No host thread, but four times the cost. Rejected.
- **For 2, the arguments of an `hvc` in a mailbox in memory.** No gain over reading the registers (786 against 819 ns). Rejected.
- **For 2, a host thread that always spins.** The fastest at every gap, but a whole core for each world. Rejected.
- **For 2, a parked thread woken for every call,** with or without the `hvc` answering the call. 1.3 to 9 µs a call, and the thread spins again after each one. Rejected.
- **For 2, a spin time of 50 µs or more.** Saves a guest that calls every 5 to 50 µs between 11% and 1% of its time, for a whole core. Rejected.
- **For 3, copying the image into guest memory,** as spike 1 does. 2.4 times slower over a first pass, and charged twice its size. Rejected.
- **For 4, accepting the second charge.** Simpler, but a world that writes a great deal through the boundary is charged up to twice its memory. Rejected.
- **For 5, `madvise` on memory the VM maps.** It gives nothing back. Rejected.
- **For 5, replacing every freed block with fresh memory.** Zero at once, but 4.91 ms per 64 MiB handed out again, against 4.09 ms for `MADV_FREE_REUSABLE` and zeroing (second sitting). Rejected; no longer the fallback.
- **For 5, giving a block back as soon as it is free.** Simplest, but a block used again costs about 1 µs a page, 14 times the zeroing of a warm one. Rejected.
- **For 6, `mach_vm_remap` with copy.** Faster to make, but the guest's writes keep faulting and are not seen in the footprint. Rejected.
- **For 6, a full copy.** It costs the whole memory for each clone. Rejected.
- **For 7, touching or locking guest memory from the host before the guest uses it.** It saves about 10% of a first touch, and makes the second charge. Rejected.
- **Moving `x0` out of the way before an `hvc`,** in case the framework took SMCCC-like calls. Not needed on this macOS. A test keeps checking it on each new macOS.
- **Several worlds in one VM,** each in its own address space, so that one process holds many worlds. The sentry would then be the only boundary between worlds, not the hardware. Rejected, and closed by the owner on 2026-12-10.
- **Waiting for the real crates before measuring.** The decisions above shape the crates of step 4, so they come first.

- **For 8, building the path index when an image is opened.** No change to carboy's format, but a world pays 18.8 ms at 1,000,000 entries and 8 MiB of memory. Rejected by carboy's ADR 0004.
- **For 9, reading large files through `read` only, and a guest's `mmap` of an image file as a copy.** Simple, and the mapping did not halve the read's time (second sitting). Rejected because the copy charges a world the mapped file's size; the owner may choose it.
- **For 10, a guest-side shim for fused calls.** Saves about 10 ms of 18, but only for a program that loads it. Rejected: under 1% of a real program's time (fourth sitting), and belljar runs unmodified programs ([ADR 0001](0001-belljar-product.md)).
- **For 11, a reader of carboy's format written in belljar.** No `no_std` constraint on carboy, but the format would be read by two pieces of code in two products. Rejected.
- **For 12, setting a bit on open only.** Simpler, but a reuse after a path appears is wrong. Rejected.
- **For 11, writing the layer in belljar's sentry, with carboy only reading.** carboy's crate stays smaller, but belljar would hold carboy's layer format. Rejected.
- **For 13, the sentry follows symlinks and `..` itself.** No resolution in carboy, but each reader of an image would hold its own rules for links. Rejected.
- **For 16, belljar keeps each program's last read set.** Nothing for the caller to keep, but belljar would keep data between runs. Rejected.
- **For 13, joining the folder's path and the name in a buffer of the slot.** Simple, but a copy for each call, and a limit on a path's length in the slot. Rejected, unless step 5 finds the hash's state too large for a slot.
- **For 14, an inode number derived from the path's hash.** Stable without carboy's help, but two paths can share it, which a program cannot tell from a hard link. Rejected.
- **For 15, keeping a spilled range in guest memory.** Simpler, but the world pays twice for it after the spill. Rejected, if step 4 shows decision 15 works.
- **For 16, no read-ahead.** Nothing to build, and every pooled world's first cold read pays the disk. Kept if step 7 shows the gain under 5 ms.

## Open questions

- **Resolved:** a process alone holds 0.5 MiB of the framework (footprint), and a VM alive 0.6 MiB more. So a pool of processes costs about 1.8 MiB of footprint per process, not 5.6 MiB.
- **Resolved:** the hardware's `svc` and `eret` are 30.0 ns of a 31.3 ns call the sentry answers (second sitting). Decision 8's fast path gains little, and costs nothing.
- **Resolved:** a pool's processes can be started ahead of a world. A world in a waiting process takes 5.8 µs, the first 34 µs (third sitting).
- **Resolved:** many worlds as processes mapping one image are charged 0.47 MiB each for it, however many there are (third sitting). The sharing of the physical pages follows from the page cache and is not measured itself.
- **Resolved:** a guest that maps part of a file gains no more than one that maps it whole (third sitting).
- **Resolved:** several worlds never share one VM. A pool costs about 2 MiB of footprint a world (third sitting), and the owner closed the question on 2026-12-10.
- **Resolved:** the warm reserve is 64 MiB, chosen by the owner on 2026-12-10, and a block above it is given back after 250 ms free, from how soon real programs take memory back (fourth sitting; decision 5).
- **Resolved:** a shim for fused calls is not worth it. It saves under 1% of a real program's time (fourth sitting; decision 10).
- **Resolved:** carboy keeps a world's memory snapshot in its file of extents, with a digest, and belljar owns its content (the owner, 2026-12-10; decision 6). carboy's ADR 0004 still lists the same question as open; carboy records its side in an ADR of its own.
