+++
id = "pae9"
title = "Processes: vfork, wait4 and exit"
date = 2026-12-11
needs = ["p3p8", "srkc", "72jc", "dpam"]
amends = ["p3p8", "srkc", "72jc"]
supersedes = []

[[claims]]
id = "c1"
text = "A vfork child runs in its parent's space with its own PID until execve gives it a space, and then the parent gets the child's PID"
check = "test crates/belljar-linux/tests/processes.rs::a_vfork_child_runs_in_its_parents_space_until_execve_gives_it_its_own"

[[claims]]
id = "c2"
text = "A child that ends is reaped with its status, WNOHANG answers 0 while it runs, and its space goes when it is reaped"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_ends_is_reaped_with_its_status_and_its_space_goes"

[[claims]]
id = "c3"
text = "A child that ends before execve releases its parent and keeps the parent's space"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_ends_before_execve_releases_its_parent_and_keeps_the_space"

[[claims]]
id = "c4"
text = "A child's descriptors name its parent's descriptions, and closing them leaves the parent's open"
check = "test crates/belljar-linux/tests/processes.rs::a_childs_descriptors_name_its_parents_descriptions"

[[claims]]
id = "c5"
text = "A child's other threads are stopped at its end"
check = "test crates/belljar-linux/tests/processes.rs::a_process_whose_threads_run_stops_them_at_its_end"

[[claims]]
id = "c6"
text = "The last thread of a child ends the child, and the first process's end ends the world"
check = "test crates/belljar-linux/tests/processes.rs::the_last_thread_of_a_child_ends_the_child_and_pid_1s_ends_the_world"

[[claims]]
id = "c7"
text = "A process table that is full refuses a new process with EAGAIN, and reaping one frees its place"
check = "test crates/belljar-linux/tests/processes.rs::a_world_has_64_processes"

[[claims]]
id = "c8"
text = "wait4 is ECHILD with no child and EINVAL for an unknown option, and a clone with CLONE_VFORK but no CLONE_VM is ENOSYS"
check = "test crates/belljar-linux/tests/processes.rs::what_is_not_a_vfork_or_a_wait_linux_answers_is_refused"

[[claims]]
id = "c9"
text = "A child that fails to start is undone"
check = "test crates/belljar-linux/tests/processes.rs::a_child_that_fails_to_start_is_undone"

[[claims]]
id = "c10"
text = "Each gibibyte of the pool is mapped for the sentry alone"
check = "test crates/belljar-hvf/src/layout.rs::the_physmap_maps_each_gib_of_the_pool_for_the_sentry_alone"

[[claims]]
id = "c11"
text = "Translation follows the address space of the vCPU that asked"
check = "test crates/belljar-hvf/src/layout.rs::translation_follows_the_space_of_the_vcpu_that_asked"

[[claims]]
id = "c12"
text = "Children run at once and are reaped in any order"
check = "test crates/belljar-hvf/tests/processes.rs::children_run_at_once_and_are_reaped_in_any_order"

[[claims]]
id = "c13"
text = "A child shares its parent's memory until execve, then has its own"
check = "test crates/belljar-hvf/tests/processes.rs::the_child_shares_its_parents_memory_until_execve_and_then_has_its_own"

[[claims]]
id = "c14"
text = "A child's threads that are running are stopped at its end, in the program and in a wait"
check = "test crates/belljar-hvf/tests/processes.rs::a_child_that_ends_stops_its_threads_in_the_program_and_in_a_wait"

[[claims]]
id = "c15"
text = "Processes waiting on the same address do not wake each other"
check = "test crates/belljar-hvf/tests/processes.rs::processes_waiting_on_the_same_address_do_not_wake_each_other"

[[claims]]
id = "c16"
text = "Many children in turn leave no space behind"
check = "test crates/belljar-hvf/tests/processes.rs::many_children_in_turn_leave_no_space_behind"
+++
# ADR pae9: Processes: vfork, wait4 and exit

## Context

This is the third of the four pieces of processes that [ADR 72jc](72jc-execve-the-sentry-loads-a-program.md) set out: `vfork` and `wait4`, with an address space for each process. The last, `fork`, copies memory and comes after.

`vfork` comes before `fork` because it is what programs that start others use. glibc's `posix_spawn` is `clone(CLONE_VM | CLONE_VFORK | SIGCHLD)` on a stack of its own, followed by `execve` in the child; Rust's `std::process::Command` uses `posix_spawn` when it can, so `cargo` starting `rustc` and a build script, and `rustc` starting the linker, are all `vfork` and `execve`. The child shares its parent's memory until its `execve`, and the parent waits until then. Nothing is copied.

Facts checked on 2026-12-11:

- A world is one VM, as Hypervisor.framework allows one VM per host process. Every process of a world must run in it, each with its own address space.
- The tables are at `TABLES` in the sentry's block: one level 1 table, which every vCPU's `TTBR0_EL1` names, and the level 2 tables after it, 112 at most. The sentry finds an entry from the level 1 table at `TABLES` (`entry` in `belljar-sentry/src/main.rs`). The host does the same to read the program's memory (`layout::translate`).
- `TCR_EL1` gives a 39-bit address space from `TTBR0_EL1` alone, with `A1` 0, so the ASID is `TTBR0_EL1`'s top byte. With `AS` 0, an ASID has 8 bits. No entry sets `nG`, so every translation is global.
- The address space by level 1 entry, each 1 GiB: 0 holds the threads' sentry stacks and the pipes' block (EL1 only); 1 holds the sentry's block and then `PROGRAM`; 2 the image; 3 the layer; from 4 the window of mappings up to the stack below `0x70_0000_0000`. The pool is at IPA `0x8_0000_0000`, and `TCR_EL1.IPS` allows 64 GiB of IPA.
- The futex waits on the host are keyed by address alone (`Crew` in `belljar-hvf/src/crew.rs`), and the first `exit_group` ends the world.
- Linux, from `clone(2)`, `vfork(2)`, `wait4(2)` and `_exit(2)`:
  - With `CLONE_VFORK` the parent is suspended until the child calls `execve` or ends. With `CLONE_VM` the child runs in the parent's memory, on the stack it was given.
  - The child gets a copy of the parent's descriptor table: its descriptors name the same descriptions.
  - `wait4(pid, status, options, rusage)` reaps a child that has ended: `pid` -1 any child, a positive one that child; `WNOHANG` answers 0 when none has ended; `ECHILD` when there is no child to wait for. The status of a child that ended with `exit_group(n)` is `n << 8`.
  - A process's `exit_group` ends all its threads, closes its descriptors, and leaves it a zombie until its parent reaps it. When the process with PID 1 of a PID namespace ends, every process of the namespace ends.

## Decision

1. **A world has up to 16 processes.** The sentry keeps a process table: each process has its PID, its parent, its descriptor table and close-on-exec marks ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md)), its address space, and its state: running, or ended with a status. Each address space has its record (the `Heap` of [ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)). Each thread belongs to one process. The first process is PID 1, and a new one takes the next thread ID as its PID, as Linux does.
   - The calling process's descriptors and its space's record are the sentry's own, and the others' are in the table; they are swapped when a call comes from another process. Every call before a second process exists costs what it did, and a call afterwards finds its process from its thread (Results).
2. **`clone` with `CLONE_VM | CLONE_VFORK` starts a process** that shares its parent's address space, on a new vCPU, with the parent's registers, the stack it was given and `x0` 0. Its descriptor table is a copy of its parent's. The parent's thread waits on the host until the child calls `execve` or ends, then gets the child's PID. Other `clone` flags for a process (`fork` without `CLONE_VM`) stay `ENOSYS` until the fourth piece.
3. **An address space of its own for each process that calls `execve`.**
   - A process that shares its parent's space gets a new one on `execve`: a level 1 table and level 2 tables of its own, from the tables' range. The entries of the sentry's block, the image, the layer, the threads' stacks and the pipes are shared by every space. A process that already has its own space gives up its old program as before ([ADR 72jc](72jc-execve-the-sentry-loads-a-program.md)).
   - Each space has an ASID, the process's slot plus one, in `TTBR0_EL1`. The program's entries are not global (`nG`), so the TLB keeps each process's apart, and a slot used again has its ASID's entries removed (`tlbi aside1is`).
   - The vCPU that runs the process switches its `TTBR0_EL1` to the new space at the point of no return, before the program is loaded, and its parent goes on there.
   - A thread a process starts runs its space: the host gives the new vCPU the `TTBR0_EL1` of the vCPU that asked.
   - The sentry finds an entry from the level 1 table of the space the calling vCPU runs, read from its `TTBR0_EL1` once per call, and the shared entries from the first space's table, so a table made for the threads' stacks or the pipes is made for every space. The block it remembers as backed is the calling space's. Both checks start once a second space exists. The host reads a program's memory through the tables of the vCPU that asked, and accepts only a level 1 table in the tables' range.
   - Tables given back are taken before new ones, so spaces made and dropped in turn do not use the range up (Tests: 200 children in turn).
   - The ring ([ADR 3ybz](3ybz-the-ring-for-host-crossings.md)) carries the writes of the first space only: its thread reads through the first space's tables, and a write from another space goes through `hvc #0`.
4. **The pool is mapped for EL1 in every space, at `0x78_0000_0000`,** with level 1 block entries, one for each GiB of the pool, so it costs no level 2 table. The sentry reaches any block of the pool through it, whatever space runs: `execve` stages its arguments in a pool block it reaches this way, and copies the new stack's image from it into the new space. This amends [ADR 72jc](72jc-execve-the-sentry-loads-a-program.md), which staged them in the free block below the stack of the old space.
5. **`exit_group` of a process other than PID 1 ends that process alone,** and so does the `exit` of its last thread.
   - Its descriptors are closed, its own address space's blocks go back to the pool, and it is a zombie with its status until reaped; its tables go when it is reaped. Its children become PID 1's.
   - Its other threads are stopped by the host (`hvc #6`, kind 4) before the caller ends. A thread may be inside the sentry, holding its lock, so the host lets a stopped vCPU leave only where that is safe: while it runs the program, or while it waits or sleeps on the host. One stopped in the sentry is stopped again until it is out, and a thread that enters the sentry after its process ended ends there. Their slots stay taken until all have left, and a new thread takes a slot only once the vCPU that ran it before has left, so no two vCPUs share a slot's sentry stack.
   - Its parent, if waiting for a `vfork`, resumes.
   - `exit_group` of PID 1 ends the world, as now, as the end of a namespace's first process ends every other.
6. **`wait4` reaps a child** with Linux's answers: the status `n << 8` at `status` if given, the `rusage` zeroed if given, `WNOHANG`, `ECHILD`. A `wait4` that must wait does so on the host, on the waiting process's counter of ended children, a word in the sentry's block, as a pipe's wait does ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md)). `waitid` is `ENOSYS` until a program needs it.
7. **The futex waits on the host are keyed by address space and address,** so two processes that wait on the same address in their own memory do not wake each other.
8. **`getpid`, `getppid` and `gettid` answer for the calling process.** `getppid` of PID 1 is 0.

### Results

Measured with ledgerbook, specs in `measurements/belljar/step-5g/` of the organisation repository, Apple M5 Pro, macOS 27.2, 10 runs per cell, ticks of a 24 MHz clock.

| What | Spec, batch | Before (`6ca8dff`) median, range | After median, range | Verdict |
|---|---|---|---|---|
| 200 rounds of `vfork`, `execve` of a static child that exits at once, and `wait4` | `spawn.toml`, `20261211T004555-c8a2` | | 443,171.5 (409,137 to 494,603) | 92 us a round |
| The same work on the host: 200 rounds of `std::process::Command` of `/usr/bin/true` (`posix_spawn` and `waitpid`) | `spawn.toml`, `20261211T004555-c8a2` | | 23,766,829 (19,610,537 to 25,767,685) | 4.95 ms a round |
| 100,000 calls the sentry answers (`close` of a descriptor not open), release | `calls.toml`, `20261211T004608-d4ac` | 55,710.5 (55,156 to 56,835) | 60,098.5 (58,346 to 61,716) | 7.9 % slower, about 1.8 ns a call |
| The whole read of ws-100000, debug, [ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)'s gate of 480,000 | `walk.toml`, `20261211T004511-0a88` | 453,072.5 (449,581 to 527,733) | 473,073 (465,142 to 546,067) | within the noise; the gate is met |
| The same, release | `walk-release.toml`, `20261211T004541-c975` | 560,616 (512,341 to 584,868) | 577,285 (551,644 to 591,024) | within the noise |

- The open question, what a `posix_spawn` and its `wait4` cost, is answered: 92 us in a world, against 4.95 ms on the host. The comparison is not like for like. The world's child is a static program of a few KiB, and the host's is a signed program linked against libSystem, as every macOS program is; the host's cost is mostly macOS starting a program. It shows that starting a process in a world costs a vCPU's start (about 35 us, [ADR srkc](../2-design/srkc-threads-each-on-a-vcpu-of-its-own.md)) plus an `execve` (about 38 us, [ADR 72jc](72jc-execve-the-sentry-loads-a-program.md)), and no more. A Linux host's `posix_spawn` of the same static program is not measured on this machine.
- Every call passes the test for a call about processes, and the sentry looks at its thread's process: about 1.8 ns a call. A first build cost 2.8 ns a call and put the debug walk over its gate (batches `20261211T004049-4037` and `20261211T004102-dcd3`, 482,401); keeping the calling process's descriptors in the sentry, testing the call's number before the process call, and making the space checks only once a second space exists brought it here (batches `20261211T004404-282b`, `20261211T004426-3544`, `20261211T004511-0a88`). The debug walk's median is 7,000 ticks under its gate.

### Tests

- `belljar-linux/tests/processes.rs`: a `vfork` child runs in its parent's space, with its own PID, its parent's PID and its thread ID, until `execve` gives it a space of its own and wakes the parent, which then gets the child's PID; a child that ends is reaped with `n << 8`, `WNOHANG` answers 0 while it runs and a wait blocks until it ends, and its space goes when it is reaped; a child that ends before `execve` releases its parent and keeps the space; a child's descriptors name its parent's descriptions, and closing them leaves the parent's open, a pipe's write end included; a child's other threads are marked as ending, then freed; the last thread's `exit` ends a child, and PID 1's ends the world; 16 processes and `EAGAIN`; `ENOSYS` for `fork`, `EINVAL` for an unaligned stack and an unknown option, `ECHILD`, `EFAULT`; a child that fails to start is undone.
- `belljar-linux/tests/properties.rs`: random calls from random threads, `clone` with `vfork`'s flags, `wait4` and `getppid` among them, never panic.
- `belljar-hvf/src/layout.rs`: the wait words lie in free words of the sentry's block; the physmap maps each GiB of the pool for EL1 alone; translation follows the level 1 table of the vCPU that asked, and refuses one outside the tables.
- `belljar-hvf/src/crew.rs`: stopped slots end their waits and sleeps, the stop waits until their vCPUs leave, and a new thread takes a slot only after the old vCPU has left it.
- `belljar-hvf/tests/processes.rs`, on the hypervisor, with the testkit's `spawn`: a child started and reaped with its status and its IDs; the child writes its parent's memory before `execve`, and its own copy after; 8 children at once, reaped in any order; a child's thread that spins in the program and one that waits on a futex are stopped at its end; a parent's wakes do not reach its child's wait at the same address; 200 children in turn, more than the processes and tables a world has. 20 runs of the file passed in a row.
- Not verified: glibc's own `posix_spawn` and Rust's `std::process::Command` in a world. They make the same `clone`, with signal calls in the child that the sentry already answers; they wait for a program of the userland pack that starts another.

## Consequences

- `posix_spawn`, and so `std::process::Command`, `make` and a shell's `exec` of a command after `vfork`, can start other programs from the image or the layer.
- A process's memory is its own after its `execve`; before, it is its parent's, as on Linux.
- The sentry's statics hold 16 process records and 16 address space records of about 8 KiB each.
- Every call costs about 1.8 ns more (Results).
- A shell's `fork` (`bash` running a pipeline) still needs the fourth piece.
- No signal reaches a process yet: a parent is not sent `SIGCHLD`, and `kill` is not answered.

## Alternatives considered

- **One VM per process.** Rejected: Hypervisor.framework allows one VM per host process, and a host process per guest process would need a channel between them for every pipe and wait.
- **One address space for every process, each program at its own addresses.** Rejected: a static program has fixed addresses, two processes would see each other's memory, and the break and the window would be split between them.
- **Switching a vCPU's tables between processes, with one vCPU per thread kept.** That is what this does: each process's threads run on vCPUs whose `TTBR0_EL1` is the process's.
- **Stop a process's other threads wherever they are.** Rejected: a thread stopped inside the sentry may hold its lock, and every other thread of the world would then wait for ever.
- **Free a stopped thread's slot at once.** Rejected: a new thread could take the slot while the old vCPU still runs on its sentry stack.
- **A copy of the parent's memory on `vfork`.** Rejected: `vfork` promises the child the parent's memory, and the copy is what `fork` will pay, not `vfork`.
