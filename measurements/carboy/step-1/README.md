# carboy step 1: the image format, version 1

The ledgerbook specs behind [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). The program is carboy's `crates/carboy-fs/measurements/layers/measure.rs`, built by each spec's setup; the trees come from [`../spike-0b/make-trees.sh`](../spike-0b/make-trees.sh) and `ampoule/measurements/ampoule/adr-0056/make-trees.sh`, and the images are packed once in `/tmp/carboy-step-1`.

| Spec | Measurement | Cells |
|---|---|---|
| `read-spec.toml` | `carboy-step-1-read` | the read by path and by entry number on `ws-100000`, `ws-flat`, `ws-1m`, `ws-1000000`, and 15 threads; two passes each |
| `cold-spec.toml` | `carboy-step-1-cold` | the read by path of `ws-100000`, `purge` before each run |
| `open-spec.toml` | `carboy-step-1-open` | opening, and the full check, of `ws-1000000` and `ws-100000` |
| `host-spec.toml` | `carboy-step-1-host` | `ws-1m` read with the host's calls and from its image, interleaved |
| `pack-spec.toml` | `carboy-step-1-pack` | a pack of `ws-100000` on the machine's threads and one, `ws-1m`, and a real mixed tree |

Run from carboy's checkout, as [the folder's README](../README.md) says.
