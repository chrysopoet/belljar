# belljar step 4b-3 measurements (ADR 0016 candidates)

- `start-fresh-region-spec.toml`, `start-kept-region-spec.toml`, `start-kept-region-kept-file-spec.toml`: the start of a world on a kept VM, three ways. Recorded in ledgerbook, measurement `belljar-step-4b3-start`, batches `20261210T112058-f7c5`, `-591a` and `20261210T112059-c9d1`.
- `phases.patch`: the scratch instrumentation (per-phase timers, reuse of a region, keeping the image file open). Apply it to belljar at `d5b8d8e` to build `start_phases.rs`, which goes in `crates/belljar-hvf/examples/`. It is not for merge: the environment switches `BELLJAR_REUSE` and `BELLJAR_KEEPFILE` are scratch.
- `start-phases` output: `critical_ns` is the sum of the top-level phases a world takes on the host, and `zero_background_ns` is the clear after a world, which a real design would run off the critical path.
