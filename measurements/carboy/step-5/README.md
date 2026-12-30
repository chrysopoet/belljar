# carboy step 5: checkpoints

The ledgerbook spec behind [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). The program is carboy's `crates/carboy-fs/measurements/layers/measure.rs` (`checkpoint`), built by the spec's setup. It packs an empty folder, writes a layer of small files over it in memory, and times a checkpoint and a rewind.

| Spec | Measurement | Cells |
|---|---|---|
| `checkpoint-spec.toml` | `carboy-step-5-checkpoint` | layers of 1,000, 10,000 and 100,000 files |

Run from carboy's checkout, as [the folder's README](../README.md) says.
