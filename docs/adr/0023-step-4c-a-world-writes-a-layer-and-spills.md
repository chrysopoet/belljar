---
number: 0023
title: "Step 4c: a world writes a carboy layer in its own memory, spills it to the layer's file past a budget, and maps the spilled pages back as clean file pages"
type: piece
status: Approved
date: 2026-12-10
amends: [0007]
needs: [0001, 0004, 0007, 0013, 0021]
---
# ADR 0023: Step 4c: a world writes a carboy layer in its own memory, spills it to the layer's file past a budget, and maps the spilled pages back as clean file pages

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0004](0004-speed-memory-and-image-reads-after-spike-1.md) fixed how step 4 writes: the sentry writes the layer with carboy's own `no_std` code (decision 11), carboy decides when a range spills and the adapter writes it with `carboy-fs` (decision 11), and a spilled range is mapped back as clean file pages (decision 15). Its step-4 row asks that a spilled range is mapped back and reads the same bytes, that a spilled 64 MiB range costs under 1 MiB of footprint, and that eight worlds reading one image add under 1 MiB each for it. [ADR 0007](0007-step-4a-a-static-program-reads-an-image.md) built the reading half, and left writing and spills to this step. It also gave `ENOENT` to a symlink whose target leaves the image, until a zone exists.

carboy now gives what this step needs (carboy's ADR 0013, 2026-12-10): a layer file whose pages live in the caller's memory, a `spill(first, count)` that writes resident pages to the file and returns the file range, and a flush at the end. carboy's `Layer` answers `NeedsSpill { first, count }` when a write would take more resident pages than its budget.

## Decision

### The layer zone

1. **A world given a layer path (`World::layer`, `belljar run --layer PATH`) gets a layer zone in its guest memory at `0xC000_0000`**, mapped by its own level-1 entry, readable and writable at EL1 only, never executable (PXN and UXN). The program cannot touch it. A world without a layer is sealed, as in step 4a.
2. **The zone holds carboy's layer and the sentry's path buffers.** The host makes the empty layer with carboy (`LayerFile::create_in`) in an anonymous mapping, and maps it into the VM before the program starts. The control block gives the sentry the zone's base, its size, the budget, the address of the path buffers and the wall time at the start.
3. **The capacity is fixed:** 32,768 entries, 4 MiB of paths, 65,536 extents and 32,768 data pages of 16 KiB (512 MiB written). **The budget in memory is 4,096 pages, 64 MiB.** The zone is at most 1 GiB. A write past the capacity is `ENOSPC`.
4. **The sentry answers the writing calls in the guest, through carboy's `Layer`:** `openat` with `O_CREAT`, `O_EXCL`, `O_TRUNC`, `O_APPEND`; `write`, `pwrite64`, `read`, `pread64`, `lseek`, `getdents64`, `fstat`, `newfstatat` (with `AT_EMPTY_PATH`), `mkdirat`, `unlinkat` (with `AT_REMOVEDIR`), `renameat`, `renameat2` (`RENAME_NOREPLACE`), `symlinkat`, `readlinkat`, `ftruncate`, `fchmod`, `fchmodat`, `utimensat`, `fsync` and `fdatasync`. carboy's outcomes become Linux errnos in one function (`layer_errno`): exists is `EEXIST`, not empty is `ENOTEMPTY`, across zones is `EXDEV`, full is `ENOSPC`.
5. **A sealed world refuses the mutating calls with `EROFS`,** and answers `pread64`, `readlinkat`, `fsync` and `AT_EMPTY_PATH` as a layer world does.
6. **One `write` takes at most 1 MiB (`MAX_WRITE`) and returns a short count past it,** as Linux allows. One call's change then needs at most 66 pages, so a spill is always enough to make room.
7. **New files and folders get the mode asked, less a umask of `022`.** The times are the wall time at the world's start plus the world's counter.
8. **While the layer holds no change, the reads take the sealed paths of step 4a.** The first change switches the world to reads through the layer for the rest of the run.

### Paths

9. **Paths are resolved by belljar over a tree, the image or the layer's merged view,** with the same rules: `.`, `..`, symlinks to a depth of 40 (`ELOOP`), `ENOTDIR` and `ENAMETOOLONG`. **This amends ADR 0007:** an absolute symlink target resolves from the world's root, and `..` at the root stays at the root, as Linux does under `chroot`. A target that leaves the image is no longer `ENOENT`, since the world's root is the only zone a step-4 world has.

### The spill

10. **A write that would pass the budget makes the sentry call the host with `hvc #4` (x0 first page, x1 count),** as carboy's `NeedsSpill` names them. The host has carboy write the pages to the layer file, takes their range out of the VM, maps that range of the file there privately and read-only, and answers. The sentry retries the write. A spill that fails ends the run with a fault, never a silent loss.
11. **The host maps the spilled range from a second, read-only descriptor of the file,** because carboy's writer is write-only.
12. **At the end of a successful run the host flushes the layer** (carboy writes the remaining pages, the tables and then the header), and unmaps the zone. **A run that fails removes the layer file,** so no half-written layer is left.
13. **The run reports `spills` and `spilled_bytes`** in `Outcome` and in `belljar run --json`. A layer path that cannot be created is `Error::LayerUnwritable` (code `layer_unwritable`, exit 1).

### The order at the start

14. **The host takes the world's region before it makes the layer,** and gives the region back to clearing if making the layer fails. Making the layer while the previous world's region was still being cleared measured 35 MiB of footprint that was not the layer's.

### Results

Measured on this machine with ledgerbook, in belljar's workspace, 2026-12-10 (specs in the organisation's `measurements/belljar/step-4c/`):

| Measurement | Batch | Runs | Result | Criterion |
|---|---|---|---|---|
| Eight worlds reading one 64 MiB image, `added_bytes` for 1 and for 8 copies | `20261210T164551-f9e8` | 5 a cell | 0 bytes for 1 copy and for 8 copies | under 1 MiB each: **met** |
| Making a world's layer, footprint (`layer_made_bytes`) | `20261210T164449-b95c` | 5 | median 7,880,704 bytes (max 7,897,112): the tables carboy clears | recorded |
| A spill of 80 MiB written through a 64 MiB budget | `20261210T164449-b95c` | 5 | 1 spill of 66,060,288 bytes; 66,093,104 freed; 0 bytes left charged | under 1 MiB after it: **met** |
| Read of `ws-100000`, sealed | `20261210T164912-b47d` | 5 | median 389,937 ticks (16.2 ms) | at most 20 ms: met |
| The same, with an empty layer | `20261210T164912-b47d` | 5 | median 398,368 ticks (16.6 ms) | recorded |
| The same, after one file is written | `20261210T164912-b47d` | 5 | median 4,792,822 ticks (199.7 ms), 12 times sealed | recorded: **a defect** (below) |

Each call answered in the guest, measured in the host test `per_call_cost_with_a_layer`: about 40 ns sealed and with an empty layer, about 206 ns after a change.

Tests: `belljar-linux/tests/layer.rs` (eleven cases: the calls, their errnos, the spill request that changes nothing, the short write, and random calls over paths of `.`, `..`, links and random bytes that never panic and give a result or an errno), `belljar-hvf/tests/layer.rs` (a program writes a tree and the layer file holds it; a sealed world refuses; a failed run leaves no file; 80 MiB spills, reads back byte for byte, and leaves under 1 MiB charged), and two `belljar-cli` tests (`--layer`, and `layer_unwritable`).

### A defect, fixed next

**A read through a layer that holds a change costs about 12 times a sealed one.** carboy's merged view (`LayerView::stat`) looks a path up in the image from the root for each component, so a deep path costs the square of its depth, and `read_at` looks it up again. Fixing it needs carboy to look up one name in a folder through the layer, with a cursor into the image. That is the next iteration, before any further step, because a `cargo build` writes as soon as it starts.

## Consequences

- A world's writes are kept in carboy's format, in a file, and read back by carboy's code. belljar holds no code that knows the layer's format.
- Written data past 64 MiB costs a world no memory: it is file pages, which the system can drop.
- Making a layer costs 7.5 MiB of footprint for its tables, because carboy clears them. The memory is fresh and already zero, so a carboy option to skip the clear would save it. It is listed for the deferred ADR, not done here.
- An absolute symlink resolves inside the world, which is what a program in a root of its own expects.
- **Not verified:**
  - **The read speed of a spilled range against a mapped image** (ADR 0004, decision 15): the bytes read back are checked, their speed is not measured apart from the run.
  - **Linux and Windows behaviour:** the Hypervisor.framework adapter runs on macOS only. The `belljar-linux` tests run on Linux in a container, and under Wine for Windows (`crosscheck`), which never counts as Windows.

## Alternatives considered

- **Writing the layer in the host, on each call.** Every write would cross to the host. Rejected by ADR 0004, decision 11.
- **Keeping spilled pages in guest memory.** The world would pay for them twice. Rejected by ADR 0004, decision 15; the measurement above shows the remap works.
- **A budget set by the caller.** A setting is an exception (general principle 4); a fixed 64 MiB keeps a world's memory bounded. Rejected until a caller needs it.
- **Splitting a large write into spills inside one call.** A short count is what Linux gives and programs handle, and it bounds a call's change to 66 pages. Rejected.
- **Resolving paths in carboy alone.** carboy resolves within the image; a world's root, `..` above it and the merged view are the world's. Rejected.

## Open questions

None. The capacity and the budget are fixed by the recommendation above, with the reason given. What remains is in the deferred list: the clear that a zeroed memory makes unneeded.
