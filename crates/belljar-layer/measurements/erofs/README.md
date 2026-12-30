# Erofs

Evaluate metadata on a disposable image. Follow the documented guest and build requirements and verify the mounted tree before comparing timings. Guest setup can require elevated access.

From the package root, check the Rust targets with `cargo check --offline --example erofs`.

From the repository root validate each spec, starting with `ledgerbook spec check crates/carboy-fs/measurements/erofs/build.toml`. Review inputs and limits before running. Keep run data in Ledgerbook.
