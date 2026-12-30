# carboy step 3: refresh from FSEvents

The ledgerbook spec behind [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). The program is carboy's `crates/carboy-fs/measurements/layers/measure.rs`, built by the spec's setup; the tree comes from `ampoule/measurements/ampoule/adr-0056/make-trees.sh`. The lines of refreshes live in `/tmp/carboy-step-3`; the first image of each line is packed outside the clock.

| Spec | Measurement | Cells |
|---|---|---|
| `refresh-spec.toml` | `carboy-step-3-refresh` | a refresh of `ws-100000` from FSEvents and by walk, unchanged and with ten files changed before each run |

Run from carboy's checkout, as [the folder's README](../README.md) says.
