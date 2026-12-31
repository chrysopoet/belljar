+++
id = "chrysopoet/vm/snapshots-clones-and-determinism"
area = "design"
needs = ["chrysopoet/vm/memory-layers-and-resets", "chrysopoet/vm/linux-runtime-and-boundary"]

[[claim]]
id = "c1"
text = "A private file mapping shares backing pages between host and guest while leaving the snapshot file untouched"
check = "test crates/poet-vm-hvf/tests/private_map.rs::a_private_file_mapping_is_one_memory_for_host_and_guest_and_the_file_stays"

[[claim]]
id = "c2"
text = "Clones resume from a snapshot in complete isolation so no clone sees another clone's writes"
check = "test crates/poet-vm-hvf/tests/clone.rs::clones_go_on_from_the_snapshot_and_none_sees_another_clones_writes"

[[claim]]
id = "c3"
text = "A clone given a verified Snapshot::checked identity skips full re-hashing only while the file metadata is unchanged"
check = "test crates/poet-vm-hvf/tests/clone.rs::a_clone_told_its_snapshot_was_checked_skips_the_check_only_while_the_file_is_unchanged"

[[claim]]
id = "c4"
text = "Prepared clones discard private writes cleanly between repeated clones and handle snapshot or world switches safely"
check = "test crates/poet-vm-hvf/tests/clone.rs::prepared_clones_discard_private_writes_and_switch_snapshots_and_worlds"

[[claim]]
id = "c5"
text = "Deterministic worlds produce identical output for the same seed and different entropy for another seed"
check = "test crates/poet-vm-hvf/tests/deterministic.rs::the_same_deterministic_world_gives_the_same_output_and_another_seed_other_random_bytes"

[[claim]]
id = "c6"
text = "A world's threads run at its configured QoS priority and never above the calling thread's priority"
check = "test crates/poet-vm-hvf/tests/priority.rs::a_worlds_threads_run_at_its_priority_and_a_kept_thread_takes_the_next_worlds"

[[claim]]
id = "c7"
text = "poet-vm CLI exposes snapshot creation, clone execution with --checked and --input/--input-file, and --deterministic mode with reviewed JSON Schema validation"
check = "command cargo test --quiet -p poet-vm-cli --test cli snapshot_clone_input_and_checked_round_trip_match_schema && cargo test --quiet -p poet-vm-cli --test cli deterministic_flag_repeats_identically_and_varies_with_seed && cargo test --quiet -p poet-vm-cli --test cli the_schema_is_the_reviewed_snapshot"
+++

# Snapshots, Copy-on-Write Clones, Determinism, and World Priority

## Current State

- **Running-world snapshots and private CoW clones:**
  - `Platform::snapshot(world, path)` runs a world until it blocks reading `stdin` with no input remaining, then serializes its extents, registers, and sentry state to `path`, returning a `Snapshot` (path, digest, memory metadata, and `Checked` file identity).
  - `World::clone_of(path)` privately maps the snapshot file (`MAP_PRIVATE`) into guest memory so clones share clean pages through the host page cache and pay memory only for the pages they dirty.
- **Fast snapshot identity verification (`Checked`):**
  - `Snapshot::checked` captures 7 host file metadata words (device, inode, length, mtime/ctime sec + nsec) with a text serialization (`Display`/`FromStr`) for cross-process passing.
  - `World::checked(identity)` allows a clone platform to skip re-hashing the snapshot file only while the on-disk metadata still matches verbatim; any change forces full digest verification.
- **Prepared clean mappings for repeated clones:**
  - `HvfPlatform::with_prepared_clones()` enables background post-run reset for workloads that repeatedly execute read-only clones of an immutable snapshot: after a clone exits, the clearing thread discards private writes, zeroes dirty blocks, and pre-maps fresh private ranges from the kept open file before the next caller arrives.
- **Deterministic execution mode (`World::deterministic(seed)`):**
  - Opt-in deterministic mode runs guest threads one at a time in deterministic ready order (yielding on waits, sleeps, exits, or an optional EL0 instruction quantum via `HvfPlatform::with_instruction_quantum`), replaces host wall-clock/entropy with a virtual clock and seeded PRNG, and fixes reported machine values.
- **World scheduling priority (`World::priority`):**
  - Supports `Priority::Normal` (default), `Priority::Utility`, and `Priority::Background`. On macOS, maps to QoS classes for every thread in the world (including kept threads on reuse) and is strictly capped so a world never runs above its caller's thread priority.
- **CLI surface (`poet-vm snapshot`, `poet-vm run --clone`, `--checked`, `--input`/`--input-file`, `--deterministic`):**
  - `poet-vm snapshot --image PATH --out PATH [...] -- PROGRAM [ARGS...]` captures a paused world into `PATH` and prints `outputs.snapshot` (`path`, `digest`, `checked`, `memory_bytes`, `output`, `output_len`) under `--json`.
  - `poet-vm run --clone PATH [--checked TOKEN] --image PATH [...] [--input TEXT | --input-file PATH]` resumes the saved snapshot without re-specifying a program; `--deterministic SEED` selects deterministic mode on fresh runs and snapshots (and returns `snapshot_refused` if passed on `--clone`).
  - All snapshot error codes (`not_paused`, `snapshot_refused`, `snapshot_unwritable`, `snapshot_unreadable`, `snapshot_damaged`, `snapshot_mismatch`, `snapshot_outdated`) and `outputs.snapshot` are published in `poet-vm schema` and pinned by `crates/poet-vm-cli/tests/snapshots/schema.json`.

## Rationale & Trade-offs

- **Snapshot at `stdin` EOF boundary:** Capturing a world cleanly when it waits for input avoids needing arbitrary asynchronous vCPU quiescence mid-syscall while naturally fitting persistent worker/session loops that receive requests over `stdin`.
- **Private `mmap` + `Checked` identity:** Reading and hashing a multi-hundred-megabyte snapshot file on every worker fork dominated startup latency. Validating inode/mtime/ctime metadata against a trusted caller's `Checked` token eliminates redundant I/O while failing safe on any file modification.
- **Opt-in determinism:** Serializing threads sacrifices multicore throughput, so determinism is requested explicitly via `World::deterministic(seed)` rather than forced globally.
- **QoS priority capping:** Speculative or background clones run at `Priority::Background` so they yield CPU to interactive work without requiring OS-level cgroups.

## Verification

- Private mappings, clones, `Checked` identity, and prepared clones: `cargo test -p poet-vm --lib checked && cargo test -p poet-vm-hvf --test private_map --test clone`
- Deterministic mode: `cargo test -p poet-vm-hvf --lib crew && cargo test -p poet-vm-hvf --test deterministic`
- Priority / QoS enforcement: `cargo test -p poet-vm-hvf --lib qos && cargo test -p poet-vm-hvf --test priority`
- CLI snapshots, clones, input, deterministic mode, and schema: `cargo test -p poet-vm-cli`
