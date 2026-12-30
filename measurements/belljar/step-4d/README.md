# belljar step 4d measurements (ADR 0024)

Where a read through a layer that holds a change spends its time. Run from belljar's checkout, so the runs go to its workspace; the spec's `setup` builds what it runs.

| Spec | Measurement | Measures |
|---|---|---|
| `walk-parts.toml` | `belljar-step-4d-walk-parts` | Each part of the `ws-100000` walk (`read_tree`'s parts: the folders only, open and close only, one read a file, whole), sealed and through a layer that holds one change |

The results and their batches are in [ADR rncn](../../../docs/adr/2026-12-10-165922-rncn-layer.md).
