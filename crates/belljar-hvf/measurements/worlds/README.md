# Worlds

Measure virtual machine setup and execution. Follow the platform, signing and input requirements in each spec. Compare only runs with matching guest inputs and successful exits.

From the package root, check the Rust targets with `cargo check --offline --example base_images --example clear_release --example clone --example deterministic --example footprint --example host_read --example host_spawn --example layer_cost --example memory --example priority --example profile --example remap --example ring --example second_world --example shared_images --example start --example start_parts --example thread_starts --example world_peak --example world_read --example zero_cost`.

From the repository root validate each spec, starting with `ledgerbook spec check crates/belljar-hvf/measurements/worlds/base-start.toml`. Review inputs and limits before running. Keep run data in Ledgerbook.
