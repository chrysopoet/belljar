+++
id = "chrysopoet/belljar/pn7j"
area = "design"
needs = ["chrysopoet/belljar/jup3", "chrysopoet/belljar/4bc4"]

[[claim]]
id = "c1"
text = "A file mapped privately into the host and into the VM is one memory: the guest sees the host's write after reading the page, the host sees the guest's writes, the file never changes, and the range mapped again shows the file"
check = "test crates/belljar-hvf/tests/private_map.rs::a_private_file_mapping_is_one_memory_for_host_and_guest_and_the_file_stays"

[[claim]]
id = "c2"
text = "Clones go on from the snapshot with their own input, give what the whole run gives after the wait, and none sees another clone's writes; the file is unchanged"
check = "test crates/belljar-hvf/tests/clone.rs::clones_go_on_from_the_snapshot_and_none_sees_another_clones_writes"

[[claim]]
id = "c3"
text = "A world that ends before it reads is NotPaused with its status and leaves no file, and a world given input is kept at the read after it"
check = "test crates/belljar-hvf/tests/clone.rs::a_world_that_ends_before_it_reads_is_not_kept_and_leaves_no_file"

[[claim]]
id = "c4"
text = "A busy sibling or resumed layer prevents a snapshot, leaves no file and allows the next world to run"
check = "test crates/belljar-hvf/tests/clone.rs::a_busy_sibling_or_a_resumed_layer_is_refused_and_nothing_is_written"

[[claim]]
id = "c18"
text = "A waiting clone validates its world before receiving input, survives a cancelled or interrupted request and returns the same output as an ordinary clone"
check = "test crates/belljar-hvf/tests/clone.rs::waiting_clone_receives_once_after_validation_and_can_abandon_a_request"

[[claim]]
id = "c19"
text = "The waiting process receives its request after mapping and before guest output"
check = "test crates/belljar-hvf/tests/clone.rs::waiting_clone_signals_readiness_after_mapping_and_before_guest_output"

[[claim]]
id = "c17"
text = "Two independent clones wake and join their own parked workers and sleeper with different inputs"
check = "test crates/belljar-hvf/tests/clone.rs::each_clone_wakes_its_own_workers_and_joins_the_sleeper"

[[claim]]
id = "c16"
text = "Clones inherit open files and keep independent writes after the original layer is gone. A damaged layer leaves no file and a retry succeeds"
check = "test crates/belljar-hvf/tests/clone.rs::layered_clones_keep_open_files_and_independent_writes"

[[claim]]
id = "c5"
text = "A snapshot of another image, a missing or damaged snapshot, and a layer requested on a read-only snapshot are refused"
check = "test crates/belljar-hvf/tests/clone.rs::a_damaged_snapshot_or_another_image_is_refused_before_anything_maps"

[[claim]]
id = "c6"
text = "A clone reads the machine's counter, so its clocks go on from its world's"
check = "test crates/belljar-hvf/tests/clone.rs::a_clone_reads_the_host_counter_so_its_clocks_go_on_from_its_world"

[[claim]]
id = "c7"
text = "The state reads back as written, and another version or damaged padding is refused; the extents become ranges only when they are the whole sentry block and whole pool blocks inside the pool"
check = "test crates/belljar-hvf/src/snapshot.rs::a_state_reads_back_as_written_and_damage_is_refused"

[[claim]]
id = "c15"
text = "A snapshot that another sentry made, or whose state is of another version, is refused as SnapshotOutdated, and the same snapshot written again unchanged still clones"
check = "test crates/belljar-hvf/tests/clone.rs::a_snapshot_another_build_made_is_refused_as_outdated"

[[claim]]
id = "c8"
text = "The platform passes the contract, clones included"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claim]]
id = "c9"
text = "Another product keeps a running world and starts clones of it through the library crates alone"
check = "test crates/belljar-consumer/tests/consumer.rs::a_caller_keeps_a_running_world_and_starts_clones_of_it"

[[claim]]
id = "c10"
text = "A read of standard input is forwarded to the host, bounded by INPUT_READ"
check = "test crates/belljar-linux/tests/answers.rs::the_standard_streams_are_pipes_and_the_working_folder_is_the_root"

[[claim]]
id = "c11"
text = "Gate: a clone of a 64 MiB world, made, run and ended on a platform in use, takes a median of at most 1 ms"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" summary --measurement belljar-clone-gate --group gap-1ms --observation clone_us --require-completed --require-median-at-most clone_us=1000"

[[claim]]
id = "c12"
text = "Gate: a clone that writes 8 MiB is charged within 1 MiB of what it writes"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" summary --measurement belljar-clone-gate --observation charge_over_written_mib --require-completed --require-median-at-most charge_over_written_mib=1MiB"

[[claim]]
id = "c13"
text = "The memory of 1, 10 and 50 clones is recorded, and 50 clones each take less memory than 50 worlds run from their start, with spreads that do not overlap"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" compare --measurement belljar-clone-swarm --observation per_clone_mib --a fresh-50 --b clones-50 --require-better clones-50"

[[claim]]
id = "c14"
text = "A clone of a world with a warm toolchain (Python 3.13 with its modules imported) runs a script in less time than the same program run whole, with spreads that do not overlap"
check = "command ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" compare --measurement belljar-clone-python --observation run_ms --a fresh --b clone --require-better clone"
+++
# Clones of a running world: a world kept at its read of standard input in a file of extents, and clones that map it privately

## Context

A caller that starts many worlds from the same warm state (a toolchain with its modules loaded, a harness at its first turn) pays the whole start for each one. The product's ADR names cloning as one of the sentry's own properties ([ADR 4bc4](2026-12-09-124338-4bc4-belljar-product.md)). A swarm of another product will start from clones of one running world, through belljar's libraries, and wants the time of a clone and the memory of each.

Facts that limit the decision:

- A world is one process VM on a kept platform: the sentry's 2 MiB block and a pool of 2 MiB blocks, with a dirty set of the blocks a world used ([ADR 2qux](2026-12-10-105108-2qux-guest-memory.md)). Host memory under a range the VM maps is replaced only after the range leaves the VM, and a framework fact a design relies on has a test ([ADR jup3](2026-12-10-105750-jup3-world-resets-a-kept-platform.md)).
- One VM per process: clones that run at the same time are in different processes, each with its own platform, so their memory can be shared only through a file the system maps into each.
- The probe of 2026-12-14 (`tests/private_map.rs`): a file mapped privately into the host and the VM is one memory for both. The guest sees the host's write after reading the page, the host sees the guest's writes, the file never changes, and the range mapped again shows the file, not the last copy. No stale page was seen.
- A program must stop at a point where its state is all in memory and registers. Where it waits for input is such a point, and the one a caller can choose without knowing the program.
- carboy keeps runs of bytes in a file of extents, checked by one digest, written whole or not at all, with pages of zeros left as holes (carboy ADR eqpx).

## Current State

1. **A world reads its standard input from the caller.** `World::input` holds its bytes, and the end of file follows them. A read of descriptor 0 is forwarded to the host, at most `INPUT_READ` (64 KiB) at a time, and the host answers it from those bytes.
2. **`Platform::snapshot(world, path)` keeps a world where it waits.** It runs the world until the program asks to read standard input with none left, then writes the world to `path` and gives a `Snapshot`: the path, the file's digest, the memory kept, and the output so far. A world that ends first is `NotPaused` with its status, and leaves no file.
3. **The snapshot is a carboy file of extents.** Extent 0 is the state: its kind and version, the SHA-256 of the sentry that made it, the waiting thread's general, vector and system registers, its thread slot, the image's root digest and length, the pool's size, the processor features, the system control value, and the machine's counter. The extent named `0x4000_0000` is the sentry's block. A writable world adds extents 1 and 2 for the layer tables and used pages, and the paths of open descriptors. Extent 3 holds the registers, wait key, mask and remaining duration of each parked sibling in queue order. Each host thread saves its own registers. A clone installs all waits before releasing any thread. Every other extent is a run of the pool's dirty blocks, named by its guest address. carboy knows none of this.
4. **`World::clone_of(path)` is a clone.** Its image must be the snapshot's (`SnapshotMismatch` otherwise), and so must the processor. A snapshot whose state is of another version, or that another sentry made, is `SnapshotOutdated`: the clone would run code and data this build does not have. The platform does not rebuild it, because only the caller can run the world to its wait again. The platform checks the file's digest once per file identity, as it does an image. It then maps each extent privately from the file over its guest range: the range leaves the VM, the file is mapped over its host memory with `MAP_PRIVATE | MAP_FIXED`, and the range comes back. It sets the registers, answers the waiting read with the clone's own input, and runs the threads until the program ends. The clear after it puts anonymous memory back over those ranges.
5. **For memory outside a writable layer, a clone is charged the pages it writes.** Its other pages are the file's, in the system's cache once for every clone on the machine.
6. **Ordinary clones keep the machine counter.** Refuse a machine clock behind the saved counter. Deterministic clones instead restore the guest clock from the sentry block, the generator position and the turn clock from version 3 of the state, and relative wait deadlines in queue order. The hardware counter stays inaccessible to their programs. Rebuild snapshots from earlier versions.
7. **A snapshot made with `World::layer` keeps its own copy of the changes.** Give the snapshot and layer separate new paths. Once the snapshot succeeds the source layer can go away. Each clone needs its own fresh `World::layer` destination. It copies the saved tables and streams the saved pages into that file before resuming the guest. The cost follows the tables and used pages. Open descriptors retain their paths and offsets. A failed restore removes the new layer.
8. **Refusals.** A sibling outside a guest futex wait or sleep, a pending wake, a host-backed wait, the ring at snapshot time, compact build layers at snapshot time, resumed layers and a mismatch between the snapshot and the request for a writable clone are refused (`SnapshotRefused`). A damaged file is `SnapshotDamaged`, and a missing one `SnapshotUnreadable`.
9. **The interface is the core's port.** `Platform` gains `snapshot`, `World` gains `input` and `clone_of`, `Error` gains seven variants, and the contract of every platform checks clones. The command has no snapshot yet.
10. **A process can prepare a read-only clone before accepting work.** `HvfPlatform::run_waiting_clone` checks the files, maps private memory and restores the reader before asking the caller for input. The caller keeps both files immutable, supplies a cancellable wait and returns no request to discard the clone. The platform clears the private pages on success, cancellation or a failed receive. Worker startup follows the request. The caller owns the processes, their admission and their lifetimes.

## Consequences

- A world of 64 MiB clones within the gate of 1 ms on a platform in use, between clones. After the platform has been idle for 20 ms, a clone takes longer than the gate on the developer's machine, so the gate is not met then; a world started fresh shows part of that idle cost, and the rest is not yet explained. The figures are in the results of claims c11 and c12, measured as `belljar-clone-gate`.
- A clone that writes 8 MiB is charged within 1 MiB of what it writes.
- 1, 10 and 50 clones of a 64 MiB world each have a footprint of a small part of a world run from its start: the snapshot's pages are in the system's cache once, and no clone's footprint counts them. Measured as `belljar-clone-swarm`, with a warm toolchain as `belljar-clone-python`.
- The first clone of a snapshot on a platform reads the whole file for its digest, so it takes longer than the clones after it.
- Clones share everything the world had at its wait: its random state, any secret it read, its process ids. A caller that needs them to differ gives each clone its own input.
- The timing and memory figures above cover worlds without writable layers. A writable clone has a private layer file and pays to copy its saved data. A pool can be kept once its workers park. Their remaining waits start again in each clone.
- A snapshot is bound to the machine's processor and the sentry that made it. A new build of belljar refuses the snapshots of the last one, and the caller makes them again.

## Alternatives considered

- **Copy the world's memory into each clone.** Each clone would pay the copy, and be charged every page. Rejected by the gate.
- **Share host memory between clones with `mach_vm_remap` or shared anonymous memory.** That works only inside one process, and one process holds one VM. A file is what the system shares between processes. Rejected.
- **Keep a world at any point, stopped from outside.** Its threads could be inside the sentry, holding its lock, or in a call forwarded to the host. Rejected for the wait for input, which the program reaches by itself.
- **Keep the snapshot in a format of belljar's own.** It would be a second store of bytes, with its own atomic write and check. Rejected for carboy's file of extents.
- **Name the producer by belljar's version.** The version does not change when the sentry's code does between releases, so a clone could run a sentry block that this build's host does not match. Rejected for the digest of the sentry's bytes.
- **Refuse an outdated snapshot as `SnapshotMismatch` or `SnapshotDamaged`.** The caller's answer differs: a mismatch asks for another image or machine, a damaged file for a fresh copy, an outdated one for the world run again. Rejected for its own identity.
- **Keep a separate layer file beside the snapshot.** A file system clone could share its pages, but the caller would have to preserve both files and keep them paired. Storing the used bytes in the snapshot lets a clone start after the original layer is gone.

## Claims

Each claim's check is in the record of this ADR.
