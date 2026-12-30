# belljar workloads

Real programs, traced in a Linux container, for the last open questions of [belljar ADR zyq4](../../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md): how many file calls a shim for fused calls would save (decision 10), and how soon programs take back the memory they free, which sizes the warm reserve (decision 5). The traces are read by `fsworkload` (`calls` and `memory`), and recorded with ledgerbook.

## The parts

| Part | Is |
|---|---|
| `Dockerfile` | The image `belljar-workloads`: Rust's Debian image with strace, git and ripgrep |
| `run.sh WORKLOAD MODE` | Runs one workload in a container and prints one JSON object. `calls` and `memory` trace it with `strace -f -y -ttt` and read the log with `fsworkload` (its release build); `time` runs it untraced and prints `program_ms`. The preparation in the container is not timed or traced |

| Workload | Does | Input |
|---|---|---|
| `read` | `find . -type f \| xargs cat` | `/tmp/belljar-gvx/ws100k`, the 100,000 files of spike 2 ([ADR zyq4](../../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md)) |
| `git` | `git status` | a clone of `repos/ledgerbook/src` |
| `rg` | `rg -c fn .` | the same clone |
| `build` | `cargo build --release --offline` | `tools/fsworkload`, without its test-only dependency |

## The specs

| Spec | Measurement | Records |
|---|---|---|
| `time-spec.toml` | `belljar-workloads-time` | Each workload's own time, untraced |
| `calls-spec.toml` | `belljar-workloads-calls` | The file calls by kind, and the runs a shim would fuse |
| `memory-spec.toml` | `belljar-workloads-memory` | Memory mapped, freed and taken again, the delay before it is, and what a 16, 64 or 256 MiB reserve keeps |

Run them as [the folder above](../README.md#running-one) says; each spec's setup builds the image.
