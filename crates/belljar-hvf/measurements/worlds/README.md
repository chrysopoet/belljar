# Worlds

Measure virtual machine setup and execution. Follow the platform, signing and input requirements in each spec. Compare only runs with matching guest inputs and successful exits.

From the package root, check the Rust targets with `cargo check --offline --example base_images --example clear_release --example clone --example deterministic --example footprint --example host_read --example host_spawn --example layer_cost --example memory --example priority --example profile --example remap --example ring --example second_world --example shared_images --example start --example start_parts --example thread_starts --example world_peak --example world_read --example zero_cost`.

From the repository root validate each spec, starting with `ledgerbook spec check crates/belljar-hvf/measurements/worlds/base-start.toml`. Review inputs and limits before running. Keep run data in Ledgerbook.

## Carboy cold builds

Use an empty case-sensitive scratch volume `V` with at least 8 GiB available.
The `origins.toml` and `build-matched.toml` specifications use the same
source and packs. Run them separately from the repository root.

1. Export Carboy revision `182da393b4982ac13b14f204e6fc1f28c12e04f2`
   (`Cargo.toml`, `Cargo.lock` and `crates`) to `$V/host`. Use
   `cargo vendor --locked --offline vendor` there and put its source
   replacement in `.cargo/config.toml`.
2. Verify and extract the arm64 Potion packs. Use the Ampoule userland
   2026.12.22 disk (tree `c09669a4e0e6af223ee626c54379cd312101737f298469b46b6945f0b578961f`)
   at `$V/root`. Copy the Rust 1.100.1 pack's `cargo` and `rustup` folders
   beneath `$V/root/usr/local`. Include empty `tmp` and `root` folders.
   Copy the vendored host project to `$V/root/work/carboy`. Pack `$V/root`
   with Carboy's `measure pack` and check its tree digest against the spec.
3. Build the release `belljar-cli` twice, once normally for `$V/base`
   and once with `--features counts` for `$V/counts`. Sign both with
   `.cargo/hypervisor.entitlements`. Select the host Rust 1.100.1 bin
   directory on PATH. Export `V` before invoking Ledgerbook.
4. Run `ledgerbook spec run crates/belljar-hvf/measurements/worlds/origins.toml`
   and `ledgerbook spec run crates/belljar-hvf/measurements/worlds/build-matched.toml`.
   Compare `wall_time` and `tree_peak_footprint` only for uninstrumented builds.
   The earlier `build-settings.toml` screen used host Rust 1.100.0.

The settings script checks all seven release libraries exist and are nonempty.
This does not prove behavioral equivalence between Linux and macOS binaries.
Each build starts with an empty target directory. Wall time includes cleanup.
The first live block peak excludes free warm blocks. A span can contain several
adjacent mappings, and a 2 MiB block can contain untouched pages.
