# belljar step 4c measurements (ADR 0023)

A world that writes a carboy layer and spills it. Run from belljar's checkout, so the runs go to its workspace; each spec's `setup` builds what it runs.

| Spec | Measurement | Measures |
|---|---|---|
| `eight-worlds.toml` | `belljar-step-4c-eight-worlds` | The footprint one image adds, for 1 world and for 8 worlds at once reading it (`added_bytes`), groups `copies-1` and `copies-8` |
| `layer-cost.toml` | `belljar-step-4c-layer-cost` | The footprint of making a world's empty layer, and what a spill of 80 MiB written through the 64 MiB budget frees and leaves charged (`measurements/worlds/layer_cost.rs`) |
| `walk-layer.toml` | `belljar-step-4c-walk` | The whole read of `ws-100000`: sealed, with an empty layer, and after one file is written (cells `sealed`, `layer`, `layer-written`) |

The results and their batches are in [ADR rncn](../../../docs/adr/2026-12-10-165922-rncn-layer.md).
