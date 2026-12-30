# carboy's measurements

The ledgerbook specs behind the figures in carboy's [ADRs](../../docs/adr/). Every run is recorded with ledgerbook in carboy's workspace, so a figure is read back from the store, not from a file here. The results are in the ADRs, not in these READMEs.

| Folder | Measures | ADR |
|---|---|---|
| [`spike-0`](spike-0/README.md) | The work of answering `getdents`, `open`, `read` and `close` from a mapped image, against the host's calls, warm and cold, on 100,000 and 1,000,000 files; the time to pack (measurements `carboy-spike-0`, `carboy-spike-0-pack`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`spike-0b`](spike-0b/README.md) | Which change makes the read and the pack faster: how a file is found, calls per file, readers, trees of other shapes and sizes, cold, and the walk (measurements `carboy-spike-0b-read`, `-trees`, `-trees-host`, `-threads`, `-cold`, `-walk`, `-walk-cold`, `-walk-trees`); then which hash, the number table, processes, the walk split by file, the full pack, misses in real workloads, number gaps and layer pages (`-lookup`, `-processes`, `-walk-split`, `-pack`, `-misses`, `-renumber`, `-layer`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`step-1`](step-1/README.md) | The image format, version 1, against the gates of ADR 0004: the read by path and by number, cold, with 15 threads, against the host; opening; the pack and its padding (measurements `carboy-step-1-read`, `-cold`, `-open`, `-host`, `-pack`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`step-2`](step-2/README.md) | Refresh by walk: unchanged trees, one file changed, entry numbers kept, against a full snapshot (measurements `carboy-step-2-refresh`, `-pack`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`step-3`](step-3/README.md) | Refresh from FSEvents against the walk: unchanged, and ten files changed (measurement `carboy-step-3-refresh`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`step-5`](step-5/README.md) | The cost of a checkpoint and a rewind against the layer's index (measurement `carboy-step-5-checkpoint`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`adr-0014`](adr-0014/README.md) | The padding that zeros after a large file, to the next 4 KiB, add to a real mixed tree, before and after (measurement `carboy-adr-0014-padding`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |
| [`open-questions`](open-questions/README.md) | What the open questions of ADRs 0004 to 0009 asked: the cost of syncing and of a refresh's parts, racy files, FSEvents history and replays, listing through a layer, folder renames, the footprint of a table, the host's read against file count, cold metadata and the order of the data (measurements `carboy-oq-*`) | [k7qa](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) |

## Running one

From carboy's checkout (`repos/carboy/src`), so the runs go to its workspace, with `ledgerbook` on the `PATH`; `CHRYSOPOET` is this repository's root:

```sh
ledgerbook spec check $CHRYSOPOET/measurements/carboy/spike-0/warm-spec.toml   # lists the cells; runs nothing
ledgerbook spec run $CHRYSOPOET/measurements/carboy/spike-0/warm-spec.toml
ledgerbook summary --measurement carboy-spike-0 --observation total_ms
```

The specs hold absolute paths, and their `[conditions]` name the machine: change both on another machine.
