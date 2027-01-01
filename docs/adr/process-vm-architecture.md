+++
id = "chrysopoet/vm/process-vm-architecture"
area = "product"

[[claim]]
id = "c1"
text = "A caller that uses only the library crates runs a program over a tree and reads back what it did"
check = "test crates/poet-vm-consumer/tests/consumer.rs::a_caller_runs_a_program_over_a_tree_and_reads_back_what_it_did"

[[claim]]
id = "c2"
text = "Every crate depends only on its allowed crates with zero sibling relative path dependencies"
check = "test crates/poet-vm-consumer/tests/architecture.rs::every_crate_depends_only_on_its_allowed_crates"

[[claim]]
id = "c3"
text = "The consumer has no internal dependencies and nothing depends on the CLI"
check = "test crates/poet-vm-consumer/tests/architecture.rs::nothing_depends_on_the_command_and_the_consumer_has_no_dependencies"

[[claim]]
id = "c4"
text = "Consolidated image and layer crates pass the end-to-end golden path consumer test"
check = "test crates/poet-vm-consumer/tests/image_golden_path.rs::the_golden_path_runs"

[[claim]]
id = "c5"
text = "poet-vm-runner provides an out-of-process HelperPlatform implementing Platform over the versioned runner protocol"
check = "test crates/poet-vm-consumer/tests/runner.rs::helper_platform_runs_and_snapshots_over_the_runner_protocol"

[[claim]]
id = "c6"
text = "The CLI runs a program, prints output and status, and emits schema-checked JSON"
check = "test crates/poet-vm-cli/tests/cli.rs::json_output_matches_the_schema_it_names"

[[claim]]
id = "c7"
text = "Host crossings go through the shared-memory ring and deliver the same bytes as ordinary calls"
check = "test crates/poet-vm-hvf/tests/ring.rs::the_ring_carries_the_same_bytes_as_the_ordinary_call"

[[claim]]
id = "c8"
text = "Concurrent ring claims deliver each request to exactly one answerer"
check = "test crates/poet-vm-ring/src/lib.rs::concurrent_claims_give_each_request_to_one_answerer"

[[claim]]
id = "c9"
text = "The first program starts with its caller-supplied environment, working directory, and standard streams"
check = "test crates/poet-vm-hvf/tests/streams.rs::the_first_program_gets_its_environment_and_its_working_folder"

[[claim]]
id = "c10"
text = "Image file calls read bytes directly from the sealed snapshot image inside the sentry"
check = "test crates/poet-vm-linux/tests/answers.rs::openat_and_read_give_the_file_bytes"

[[claim]]
id = "c11"
text = "Guest recovery probes cleanly separate EL1 sentry traps from host VM exits with identical deterministic checksums"
check = "test crates/poet-vm-hvf/tests/recovery_profile.rs::recovery_probe_separates_sentry_traps_from_vm_exits_with_exact_checksum_parity"
+++

# Process VM Architecture, Sentry Ring, Consolidated Image Crates, and Runner

## Current State

- **No-guest-kernel process VM:** `poet-vm` runs an untrusted aarch64 Linux program in a hardware-isolated virtual machine without booting a guest kernel. A small `no_std` sentry (`poet-vm-sentry` + `poet-vm-linux`) executes at EL1 and answers Linux system calls directly from a sealed read-only snapshot image and a copy-on-write layer. Unsupported syscalls fail fast with `UnknownCall` rather than being guessed.
- **Hexagonal crate layout and consolidated image/layer stack:**
  - `poet-vm` defines the core `World`, `Outcome`, `Error`, `Cancel`, `Boundary`, and `Platform` ports.
  - `poet-vm-hvf` implements `Platform` on Apple silicon macOS via `Hypervisor.framework` (verified platform; KVM and WHP adapters are separate future ports).
  - `poet-vm-image` (`no_std` snapshot image format, reader, path resolution, read set, diff, extents, and layers), `poet-vm-layer` (host walker, atomic snapshot writer, `MappedImage`, `LayerFile`, `LayerTree`), `poet-vm-erofs` (EROFS sidecar image builder), and `poet-vm-fsevents` (macOS FSEvents watcher) live inside the `poet-vm` workspace.
  - `poet-vm-runner` provides an out-of-process `HelperPlatform` over a versioned framed stdio protocol so unsigned host applications can run VMs in a dedicated, entitlement-bearing helper process.
  - `poet-vm-cli` is the thin CLI adapter (`preflight`, `run`, `schema`) with consistent exit codes (`0` completed, `1` platform failure, `2` invalid request, `130` cancelled, `141` closed pipe), `--json`/`--json-details`, and `schema` validation.
  - `poet-vm-consumer` verifies architecture dependency rules and end-to-end library isolation.
- **Machine layout and ring transport:**
  - Guest stage-1 uses 4 KiB pages on the hypervisor's default 16 KiB stage-2 granule (all host mappings aligned to 16 KiB). CPU feature fields are masked before first instruction; SME is disabled.
  - Host crossings go through a shared-memory ring (`poet-vm-ring`, at `0x4010_0400` in the EL1-only sentry block) answered by a host thread without exiting the vCPU; `hvc` remains for blocking waits and faults.
- **Program launch and streams:** `World::at(path)` resolves an executable or `#!` script inside the image; `World::env`, `World::dir`, and `World::streams` pass environment variables, working directory, and live host pipes/terminals into the first program.
- **Conformance and workload harness:** Linux compatibility is verified against pinned LTP and gVisor baselines (`docs/compatibility.md`) and a scripted Node tool-call harness (`tests/harness/turn.js`).

## Rationale & Trade-offs

- **No guest kernel:** Eliminating a Linux kernel removes boot latency, guest page-cache duplication, and kernel attack surface while allowing sub-millisecond warm resets and direct read-only mapping of host snapshot images. The trade-off is implementing the required Linux aarch64 ABI directly in `poet-vm-linux` and refusing unsupported kernel subsystems (`io_uring`, namespaces, `ptrace`, `pidfd`) explicitly.
- **Consolidated image/layer workspace and `poet-vm-runner`:** Keeping `poet-vm-image`, `poet-vm-layer`, `poet-vm-erofs`, `poet-vm-fsevents`, and `poet-vm-runner` in one workspace eliminates cross-repo lockstep churn and lets embedders adopt `poet-vm` from a single dependency without signing their own host binaries with `com.apple.security.hypervisor`.
- **Shared-memory ring over pure `hvc` traps:** Avoiding VM exits on hot host crossings cuts per-call overhead significantly while keeping the guest completely isolated from the EL1-only ring memory.

## Verification

- Architecture and consumer isolation: `cargo test -p poet-vm-consumer`
- CLI contract and schema: `cargo test -p poet-vm-cli --test cli`
- Sentry file answers and ring transport: `cargo test -p poet-vm-linux --test answers && cargo test -p poet-vm-ring && cargo test -p poet-vm-hvf --test ring --test streams`
- Full Linux compatibility matrix: [docs/compatibility.md](../compatibility.md)
