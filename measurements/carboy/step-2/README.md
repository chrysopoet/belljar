# carboy step 2: refresh by walk

The ledgerbook specs behind [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). The program is carboy's `crates/carboy-fs/measurements/layers/measure.rs`, built by each spec's setup; the trees come from [`../spike-0b/make-trees.sh`](../spike-0b/make-trees.sh) and `ampoule/measurements/ampoule/adr-0056/make-trees.sh`. The lines of refreshes live in `/tmp/carboy-step-2`; the first image of each line is packed outside the clock.

| Spec | Measurement | Cells |
|---|---|---|
| `refresh-spec.toml` | `carboy-step-2-refresh` | a refresh of unchanged `ws-100000`, `ws-flat` and `ws-1000000`, and of `ws-100000` with one file changed before each run |
| `pack-spec.toml` | `carboy-step-2-pack` | a full snapshot of `ws-100000`, `ws-flat` and `ws-1000000`, to compare with |

Run from carboy's checkout, as [the folder's README](../README.md) says.
