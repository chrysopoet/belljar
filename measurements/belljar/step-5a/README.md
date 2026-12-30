# belljar step 5a measurements (ADR 0026)

A guest's `mmap` of image files, on `ws-1m` (1,000 files of 1 MiB). Run from belljar's checkout; each spec's `setup` makes the tree, the image and the programs.

| Spec | Measurement | Measures |
|---|---|---|
| `footprint.toml` | `belljar-step-5a-footprint` | The footprint a world adds by mapping every file, and by reading them into one buffer (`measurements/worlds/footprint.rs --map-files`) |
| `speed.toml` | `belljar-step-5a-speed` | Both passes of `map_files`, by mapping and by `read`, in one world |
| `ws-1m-host.toml` | `belljar-step-5a-ws-1m-host` | The read against the host doing the same work (`measurements/worlds/host_read.rs`), in a fresh process and in the second world of a process (`measurements/worlds/second_world.rs`) |

The results are in [ADR tu5k](../../../docs/adr/2026-12-10-174524-tu5k-image-file-mappings.md).
