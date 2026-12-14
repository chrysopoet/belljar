# ADR pn7j: Clones of a running world: a world kept at its read of standard input in a file of extents, and clones that map it privately

## Context

A caller that starts many worlds from the same warm state (a toolchain with its modules loaded, a harness at its first turn) pays the whole start for each one. The product's ADR names cloning as one of the sentry's own properties ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A swarm of another product will start from clones of one running world, through belljar's libraries, and wants the time of a clone and the memory of each.

Facts that limit the decision:

- A world is one process VM on a kept platform: the sentry's 2 MiB block and a pool of 2 MiB blocks, with a dirty set of the blocks a world used ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). Host memory under a range the VM maps is replaced only after the range leaves the VM, and a framework fact a design relies on has a test ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)).
- One VM per process: clones that run at the same time are in different processes, each with its own platform, so their memory can be shared only through a file the system maps into each.
- The probe of 2026-12-14 (`tests/private_map.rs`): a file mapped privately into the host and the VM is one memory for both. The guest sees the host's write after reading the page, the host sees the guest's writes, the file never changes, and the range mapped again shows the file, not the last copy. No stale page was seen.
- A program must stop at a point where its state is all in memory and registers. Where it waits for input is such a point, and the one a caller can choose without knowing the program.
- carboy keeps runs of bytes in a file of extents, checked by one digest, written whole or not at all, with pages of zeros left as holes (carboy ADR eqpx).

## Decision

1. **A world reads its standard input from the caller.** `World::input` holds its bytes, and the end of file follows them. A read of descriptor 0 is forwarded to the host, at most `INPUT_READ` (64 KiB) at a time, and the host answers it from those bytes.
2. **`Platform::snapshot(world, path)` keeps a world where it waits.** It runs the world until the program asks to read standard input with none left, then writes the world to `path` and gives a `Snapshot`: the path, the file's digest, the memory kept, and the output so far. A world that ends first is `NotPaused` with its status, and leaves no file.
3. **The snapshot is a carboy file of extents.** Extent 0 is the state: the waiting thread's general, vector and system registers, its thread slot, the image's root digest and length, the pool's size, the processor features, the system control value, and the machine's counter. The extent named `0x4000_0000` is the sentry's block. Every other extent is a run of the pool's dirty blocks, named by its guest address. carboy knows none of this.
4. **`World::clone_of(path)` is a clone.** Its image must be the snapshot's (`SnapshotMismatch` otherwise), and so must the processor. The platform checks the file's digest once per file identity, as it does an image. It then maps each extent privately from the file over its guest range: the range leaves the VM, the file is mapped over its host memory with `MAP_PRIVATE | MAP_FIXED`, and the range comes back. It sets the registers, answers the waiting read with the clone's own input, and runs the threads until the program ends. The clear after it puts anonymous memory back over those ranges.
5. **A clone is charged the pages it writes.** Its other pages are the file's, in the system's cache once for every clone on the machine.
6. **The guest's counter is the machine's.** A clone's clocks go on from its world's, never back. A clone is refused when the machine's counter is behind the snapshot's, as after a restart. A clone's `elapsed_ticks` count from its world's first instruction.
7. **What is refused, before anything is written or mapped:** a world with more than one running thread, a world with a layer, a platform with the ring on, and a clone with a layer (`SnapshotRefused`). A damaged file is `SnapshotDamaged`, and a missing one `SnapshotUnreadable`.
8. **The interface is the core's port.** `Platform` gains `snapshot`, `World` gains `input` and `clone_of`, `Error` gains six variants, and the contract of every platform checks clones. The command has no snapshot yet.

## Consequences

- A world of 64 MiB clones in a median of 0.32 ms on a platform in use (1 ms between clones), against the gate of 1 ms. After 20 ms idle, a clone takes a median of 1.2 ms on the developer's loaded machine, so the gate is not met then. A world started fresh shows half of that idle cost (0.25 against 0.49 ms), and the rest is not yet explained.
- A clone that writes 8 MiB is charged 0.17 to 0.20 MiB more than it writes, within the 1 MiB of the gate.
- 1, 10 and 50 clones of a 64 MiB world, each writing 1 MiB in its own process, each have a footprint of 4.2 MiB, against 67.2 MiB for each world run from its start. The snapshot's pages are in the system's cache once, and no clone's footprint counts them.
- Python 3.13 with its modules imported runs a short script in a clone in a median of 6.6 ms, against 82.5 ms run whole.
- The first clone of a snapshot on a platform reads the whole file for its digest: about 140 ms for 76 MiB.
- Clones share everything the world had at its wait: its random state, any secret it read, its process ids. A caller that needs them to differ gives each clone its own input.
- A clone's writes to files are not kept, and a world with threads cannot be kept. Each is a later step.
- A snapshot is bound to the machine's processor and the sentry that made it.

## Alternatives considered

- **Copy the world's memory into each clone.** Each clone would pay the copy, and be charged every page. Rejected by the gate.
- **Share host memory between clones with `mach_vm_remap` or shared anonymous memory.** That works only inside one process, and one process holds one VM. A file is what the system shares between processes. Rejected.
- **Keep a world at any point, stopped from outside.** Its threads could be inside the sentry, holding its lock, or in a call forwarded to the host. Rejected for the wait for input, which the program reaches by itself.
- **Keep the snapshot in a format of belljar's own.** It would be a second store of bytes, with its own atomic write and check. Rejected for carboy's file of extents.
- **A clone that writes its own copy of the snapshot's layer.** Not needed by the first callers, and it needs carboy to start a layer from a kept one. Left to the plan.

## Claims

Each claim's check is in the record of this ADR.
