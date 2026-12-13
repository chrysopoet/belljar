+++
id = "naan"
title = "fork: a child in a copy-on-write space"
date = 2026-12-11
needs = ["p3p8", "srkc", "72jc", "pae9", "9up4"]
amends = ["p3p8", "pae9"]
supersedes = []

[[claims]]
id = "c1"
text = "clone without CLONE_VM starts a child with a copy of the parent's memory, and the parent is answered the child's PID without waiting"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_has_a_copy_of_its_parents_space_and_the_parent_goes_on"

[[claims]]
id = "c2"
text = "A forked child has one thread, the one that forked, and a copy of the descriptors"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_has_one_thread_and_a_copy_of_the_descriptors"

[[claims]]
id = "c3"
text = "glibc's fork writes the child's ID word in the child's memory and the parent's in the parent's"
check = "test crates/belljar-linux/tests/processes.rs::glibcs_fork_writes_the_child_id_word_in_the_child_and_the_parent_one_in_the_parent"

[[claims]]
id = "c4"
text = "A forked child that ends is reaped and its space goes"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_that_ends_is_reaped_and_its_space_goes"

[[claims]]
id = "c5"
text = "execve in a forked child keeps its space and makes no third space"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_keeps_its_space_through_execve"

[[claims]]
id = "c6"
text = "A fork with flags it does not carry is ENOSYS, and an unaligned stack is EINVAL"
check = "test crates/belljar-linux/tests/processes.rs::what_a_fork_is_refused_for"

[[claims]]
id = "c7"
text = "A fork with no process or no space left is EAGAIN and leaves nothing behind"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_with_no_process_or_no_space_left_is_refused_and_leaves_nothing"

[[claims]]
id = "c8"
text = "A fork that fails to start is undone with its space"
check = "test crates/belljar-linux/tests/processes.rs::a_fork_child_that_fails_to_start_is_undone_with_its_space"

[[claims]]
id = "c9"
text = "A shared block is free only when its last holder lets go"
check = "test crates/belljar-linux/src/pool.rs::a_shared_block_is_free_when_its_last_holder_lets_go"

[[claims]]
id = "c10"
text = "A block shared by a fork is read but never written by the host"
check = "test crates/belljar-hvf/src/layout.rs::a_block_a_fork_shares_is_read_but_never_written_by_the_host"

[[claims]]
id = "c11"
text = "A write by a forked process copies the whole block and the other process keeps its bytes"
check = "test crates/belljar-hvf/tests/copies.rs::a_forks_write_copies_the_whole_block"

[[claims]]
id = "c12"
text = "Forked processes each see only their own writes, and a grandchild sees its parent's writes but not its grandparent's later ones"
check = "test crates/belljar-hvf/tests/fork.rs::a_child_and_its_parent_each_see_only_their_own_writes"

[[claims]]
id = "c13"
text = "Eight children writing the same blocks each see none of the others' writes"
check = "test crates/belljar-hvf/tests/fork.rs::many_children_write_the_same_blocks_and_none_sees_another"

[[claims]]
id = "c14"
text = "A forked child's own ID and its ID word are in its own memory only"
check = "test crates/belljar-hvf/tests/fork.rs::the_child_has_its_own_id_and_its_id_word_is_written_in_its_memory_alone"

[[claims]]
id = "c15"
text = "A fork that runs out of page tables is refused and the parent keeps writing"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_that_runs_out_of_tables_leaves_the_parent_as_it_was"

[[claims]]
id = "c16"
text = "The sentry's own reads into shared memory leave the other process alone"
check = "test crates/belljar-hvf/tests/fork.rs::the_sentrys_own_writes_into_shared_memory_leave_the_other_space_alone"

[[claims]]
id = "c17"
text = "A child never sees a counter that a thread of its parent changes"
check = "test crates/belljar-hvf/tests/fork.rs::a_child_does_not_see_the_writes_of_a_thread_its_parent_runs"

[[claims]]
id = "c18"
text = "A fork takes no block, and the first write after it takes one"
check = "test crates/belljar-hvf/tests/fork.rs::a_fork_costs_no_block_and_a_write_costs_one"
+++
# ADR naan: fork: a child in a copy-on-write space

## Context

[ADR dyyp](../8-process/dyyp-what-steps-5-and-6-still-need-after-kept-vcpus.md) recommends `fork` first. It is the fourth piece of processes that [ADR 72jc](72jc-execve-the-sentry-loads-a-program.md) set out, after `execve`, pipes and `vfork` ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)). The loop of this ADR runs to the phase-3 gate, a `cargo build` in a world within 25 % of the host.

Facts checked on 2026-12-11, in a Linux container (the `belljar-workloads` image of `measurements/belljar/workloads/`, aarch64, Rust 1.100.1) with `strace -f` on `cargo build --release --offline` of a crate with no dependencies (29,418 lines of trace, 75 processes and threads):

- **`cargo` starts `rustc` with a plain `clone(SIGCHLD)`, not a `vfork`.** Rust's `Command` uses `posix_spawn` only when the command has no `pre_exec` hook, and `cargo` sets one for the jobserver. The trace shows `socketpair`, `clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|CLONE_CHILD_SETTID|SIGCHLD)`, `dup3`, `chdir`, `execve` for each `rustc`. So `fork` is on the gate's path.
- Everything else of the trace the sentry does not yet answer, for the next ADRs: `tgkill` with a `SIGUSR1` handler and `rt_sigreturn` (the jobserver's helper thread is interrupted with it), `epoll_create1`, `epoll_ctl`, `eventfd2`, `socketpair` (a `SOCK_SEQPACKET` pair), `recvfrom`, `chdir`, `linkat`, `fchown`, `getrusage`, `umask`, `/proc/self/exe`.
- A world is one VM, so every process runs in it, each in an address space of its own ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)). A program's memory is 2 MiB blocks of the pool, each an entry of a level 2 table ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)); a space is a level 1 table and level 2 tables from a range of 112 tables.
- The sentry reaches program memory through the program's own addresses in the caller's space, and any pool block through the physmap, which maps the pool for EL1 and is not subject to the program's entries ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)). The host reads and writes program memory through the tables of the vCPU that asked, by `layout::translate`.
- [ADR 9up4](../2-design/9up4-a-clean-start-kept-vcpus-and-rules-for-host-memory.md)'s rules for host memory: host memory under a mapped range is never replaced, and a page the host executes is never mapped.

## Decision

1. **`clone` without `CLONE_VM` is a `fork`.** Its flags are the exit signal (`SIGCHLD` or none) and glibc's options, `CLONE_CHILD_SETTID`, `CLONE_CHILD_CLEARTID`, `CLONE_PARENT_SETTID` and `CLONE_SETTLS`; any other flag is `ENOSYS`. The child is a new process with one thread, the thread that forked, with its registers, `x0` 0 and the parent's stack pointer when no stack is given, its own PID, a copy of the descriptors ([ADR dpam](dpam-descriptions-pipes-and-duplicates.md)) and a copy of the parent's record of its memory (`Heap`). The parent is answered the child's PID and is not made to wait. A world with no records of spaces answers `ENOMEM`, one with no process left `EAGAIN`.
2. **A copy-on-write block is a block the entries of two spaces name, read-only.** `Memory::fork_space` makes a level 1 table, copies each of the calling space's level 2 tables, and in both copies marks every backed block of the program read-only (`AP[2]`) with a software bit (`COW`, bit 55). The pool counts the extra holders of each block (`Pool::share`, a byte a block, cleared by `reset`); `Pool::free` is one holder's letting go, and the block is free when none is left. A world that never forks has no read-only block and no write is checked.
3. **A write to a shared block gives the writer a block of its own.**
   - **From the program:** a permission fault on a write is handled by `sentry_abort`: when the other spaces have let go of the block (`Pool::is_shared` is false) the entry is made writable; otherwise a block is taken, the 2 MiB copied through the physmap, the copy cleaned for code, the entry made invalid, its TLB entries removed, and the new entry written (break before make). The old block loses a holder.
   - **From the sentry:** `bytes_mut`, a read into program memory (`pipe_copy`) and `zero` make the blocks writable first. A shared block zeroed whole is let go of and not copied. A forwarded `getrandom`, which the host answers by writing, has its buffer made writable at the sentry's check.
   - **From the host:** `layout::translate` reads a block with `COW` set and refuses to write one, so no host write reaches a shared block (the host writes only `getrandom`'s buffer).
4. **The parent's stale translations are removed:** the parent's ASID is invalidated on every vCPU (`tlbi aside1is`) after its entries are made read-only, and the child's before it runs. A write by another thread of the parent that lands between the marking and the invalidation is before the fork, as on Linux.
5. **The child starts in its own space.** `hvc #5` takes the child's `TTBR0_EL1` in `x4`; `layout::is_space` accepts only a table of the tables' range with an ASID of 1 to 16. The child's ID word (`CLONE_CHILD_SETTID`) is written with the processor in the child's space, and the parent's (`CLONE_PARENT_SETTID`) in the parent's after the copy, so each sees its own.
6. **A space is found past one that waits to be reaped** (amends [ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)): `free_space` takes the first space no process runs and none unreaped holds, where ADR pae9's `execve` took the first one no process runs and failed if it was held, so a parent with one unreaped child could not start a second (found by the test of 15 children that end before they are reaped).
7. **A fork that cannot be made leaves nothing:** when a table runs out, the copies made so far are given back and the parent is untouched (`ENOMEM`); a child the host could not start is undone with its space (`drop_space`).
8. **The granule is the block, 2 MiB.** A copy costs a block; its price is in Results. A 4 KiB granule (level 3 tables) is the alternative below.

### Results

Measured with ledgerbook, specs in `measurements/belljar/step-5i/` of the organisation repository, Apple M5 Pro, macOS 27.2, release builds, 10 runs per cell, ticks of a 24 MHz clock, the machine at a load average of 3.4 (other work ran). "Before" is `114b9e2`.

| What | Spec, batch | Median, range | Reading |
|---|---|---|---|
| 200 rounds of `fork`, a child that exits at once, and `wait4`, a process that touched 0 MiB | `fork.toml`, `20261211T021325-8860` | 478,246 (410,864 to 2,588,907) | 100 us a round |
| The same, 16 MiB | the same | 489,747 (421,053 to 520,601) | 102 us |
| The same, 128 MiB | the same | 558,059 (494,064 to 582,622) | 116 us |
| The same, 512 MiB | the same | 740,737 (725,391 to 1,006,525) | 154 us |
| The first write of a child in each block of 16 MiB, 8 blocks | `touch.toml`, `20261211T021351-5620` | 64,703 (54,216 to 68,637) | 8,088 ticks, 337 us a block copied |
| The same, 64 MiB (32 blocks) and 256 MiB (128 blocks) | the same | 229,442 (205,207 to 235,402); 734,747 (715,122 to 762,608) | 299 us and 239 us a block |
| The same, 16, 64 and 256 MiB, without the clean for code after the copy (an experiment, code restored) | `touch.toml`, `20261211T021455-2b55` | 68,703; 231,540; 737,614 | The clean costs nothing measurable here |
| 200 rounds of `vfork`, `execve` and `wait4` ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)), before and after | `spawn.toml`, `20261211T021358-ca2c` | 319,874 (288,332 to 369,705) and 325,717 (262,826 to 363,645) | Within the noise |
| The whole read of ws-100000, debug, [ADR jf7t](../6-quality/jf7t-step-4a-the-walk-meets-its-gate.md)'s gate of 480,000, before and after, on a quiet machine (20 runs each, interleaved) | `walk.toml`, `20261211T022245-c963` | before 478,841 (474,089 to 493,938), after 471,774 (468,020 to 487,445); wall time 249.0 ms and 254.6 ms | The after build is not slower and meets the gate. A first sitting under load (average 3.4, `20261211T021404-dcf0`) gave 477,774 and 482,416, which is the noise of that load |
| A world's start, last clear done (gap 2) and right after another (gap 0), before and after | `start.toml`, `20261211T021414-f932` | 192,126 and 375,209 ns before; 189,708 and 380,208 ns after | Within the noise: the pool's 16 KiB of share counts cost nothing measurable |

- A `fork` costs the copies of the level 2 tables (about 100 us for a process of any size up to 512 MiB, 154 us at 512 MiB) and no block. The copy of a block is paid by the first writer, at about 240 to 340 us a block of fresh memory, which is the first touch of the host's memory ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md) measured 144 us for a touch) and the copy. Rounds of fork and exit reuse warm blocks and cost 100 us in all, with the child's stack, ID word and `libc` blocks copied.
- A child needs three blocks to run before it writes anything of its own: the sentry's stack for its slot, its program's stack, and the block of its ID word (`memory` test). A process of 16 MiB shares 8 blocks and copies one for each it writes.

### Tests

- `belljar-linux/src/pool.rs`: a shared block is free when its last holder lets go; only a block in use is shared; a reset forgets the shares; the count is a byte.
- `belljar-linux/tests/processes.rs`, with a memory that names spaces: a fork child has a space of its own, a new PID, its parent's PID, and the parent is not made to wait; glibc's ID words are written in the right space (the entry count shows the processor went to the child's space and back); a child has one thread and a copy of the descriptors, a pipe end closed by the child stays open in the parent; a child that ends is reaped, and its space goes when it is reaped; `execve` in a child makes no third space; refusals (`CLONE_FS`, `CLONE_FILES`, an unknown flag, a bad exit signal, an unaligned stack); 15 children in turn that end unreaped, `EAGAIN` at 16, and a place free once one is reaped; a child that fails to start is undone with its space. `tests/properties.rs`: random calls from random threads, `fork` among them, never panic.
- `belljar-hvf/src/layout.rs`: the host reads a block with `COW` and refuses to write it, refuses a read-only block without it; `is_space` accepts only a table of the range with an ASID of 1 to 16.
- `belljar-hvf/tests/fork.rs`, on the hypervisor, with the testkit's `fork`: a child and its parent each see only their own writes to a static, the stack and 16 MiB, ordered through pipes; 8 children write the same blocks and none sees another's; a grandchild sees its parent's writes and not its grandparent's later ones; the sentry's `read` and `getrandom` into shared memory leave the other space alone; the child's own ID and its ID word, written in its memory only; `execve` in a child; free memory falls by the three blocks a child runs on and by one for each block written, and returns when the child ends; a fork that runs out of tables is refused with `ENOMEM` twice and leaves the parent writing; a thread of the parent that writes a counter without stopping is never seen to change by a child. The files passed 20 times in a row together with the process, thread, pipe and exec tests.
- Not verified: Linux's own behaviour for a `fork` race (a write by another thread at the instant of the fork) is not tested against the reference; the conformance suite of ADR dyyp item 2 is the way and is not built.

## Consequences

- `cargo` can start `rustc` and a shell can start a pipeline's commands: the next ADRs (signals, `poll` and `epoll`, `/proc`) are what the trace still needs.
- A fork of any process costs about 100 to 150 us and no memory at once; the first writes after it cost a block each, so a long-running process that forks often pays the copy of every block it writes while a child lives, as on any copy-on-write system but at 2 MiB, not 4 KiB.
- A process that touches many GiB of its window keeps a level 2 table for each until it ends, and a fork of it needs as many again from the 112 of a world: a process with more than about 55 of them cannot fork (`ENOMEM`, tested at 90). Freeing an empty table, or a larger range, is a later change, listed in the deferred ADR.
- A world that forks counts each shared block once in `sysinfo`'s free memory.
- Every program memory write by the sentry in a world that has forked walks the entry of each block it writes.

## Alternatives considered

- **Copy every block at the fork.** Rejected: it costs the whole of a process's memory (the 512 MiB process would copy 256 blocks, tens of milliseconds, against 154 us), and `cargo` forks with a large heap and execs at once.
- **4 KiB pages (level 3 tables) for copy-on-write.** The copy would be 4 KiB, not 2 MiB. Not chosen now: every backed block would need a 4 KiB table, the give-back and the pool are in blocks ([ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)), and the measured cost of a copy matters only for the first writes of a child before its `execve`, which is a few blocks. To reconsider if the gate's build is dominated by the copies.
- **Copy-on-write in the stage-2 tables of the VM.** Rejected: Hypervisor.framework gives one VM per host process and maps stage 2 for the whole VM, so two processes could not have different blocks at the same guest address without one VM each ([ADR pae9](pae9-processes-vfork-wait4-and-an-address-space-each.md)).
- **A reference count in the entry.** Rejected: the entries are the walker's; the count is the pool's, with the block, and is not touched by the hardware.
- **Share the page tables' level 2 tables until a write.** Rejected: a table that names blocks read-only for one space and writable for another would have to be split at the first write, with the same copy and more state.
- **`vfork` semantics for every `fork`.** Rejected: a child that writes before its `execve` would change its parent's memory, and a shell's `fork` runs builtins in the child.
