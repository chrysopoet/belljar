# poet-vm-cli

The `poet-vm` command: an adapter over the core and `poet-vm-hvf`. It parses arguments, runs, and prints.

- `poet-vm run --image PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH | --resume-layer PATH] [--deterministic SEED] [--input TEXT | --input-file PATH] [--json | --json-details] -- PROGRAM [ARGS]`: the program's output on stdout; its status is in the `--json` outcome and on stderr, and poet-vm exits 0 when the run completed. With `--layer`, the program's writes are kept in a new poet-vm layer at that path ([ADR rncn](../../docs/adr/memory-layers-and-resets.md)); a file already there is refused, never replaced. With `--resume-layer`, the run goes on from the layer an earlier run wrote at that path over the same image and adds its writes to it; a file that is not such a layer is `layer_refused`, and a failed run leaves it as it was. Without either, the world is read-only. With `--base`, the image is read over the base `poet-vm-image` keeps its unchanged files in ([ADR kpw8](../../docs/adr/memory-layers-and-resets.md)); an image that needs one and is given none, or another, is `image_base_mismatch`. With `--shared`, repeated in the image's order, it is read with the whole images it keeps files' data in, such as a root or a toolchain; images missing, out of order or others are `image_shared_mismatch`. With `--deterministic SEED`, the run uses the single-turn deterministic scheduler, virtual clock, fixed machine values and seeded PRNG. With `--input TEXT` or `--input-file PATH` (`-` for stdin), those bytes are provided as standard input.
- `poet-vm snapshot --image PATH --out PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH] [--deterministic SEED] [--input TEXT | --input-file PATH] [--json] -- PROGRAM [ARGS]`: runs PROGRAM until it blocks reading standard input with none left and writes a reusable snapshot file to `--out PATH`. With `--json`, prints `path`, `digest`, `checked`, `memory_bytes`, `output`, and `output_len` matching `outputs.snapshot` in `poet-vm schema`.
- `poet-vm run --clone PATH [--checked TOKEN] --image PATH [--base PATH] [--shared PATH]... [--layer PATH | --compact-layer PATH] [--input TEXT | --input-file PATH] [--json | --json-details]`: resumes a saved snapshot without a `PROGRAM` argument, feeding `--input` or `--input-file` to its waiting stdin read. Passing `--checked TOKEN` from `snapshot --json` skips re-hashing the snapshot file while its metadata is unchanged.
- `poet-vm schema`: JSON Schema of the `preflight`, `run`, `run_details`, and `snapshot` outputs and of the errors with every code. `poet-vm` reads no structured input (an image and a program file), so the schema has no `input` part. Its snapshot is `tests/snapshots/schema.json`; a change to the interface changes that file in the same change. Every `--json` outcome and every JSON error a test produces is checked against it with the `jsonschema` crate, a dev-dependency only; the outcome, its read set and an error allow no key the schema does not name ([ADR qsu9](../../docs/adr/process-vm-architecture.md)).
- Every command takes `--help`/`-h` and `--version`/`-V` before its own `--`; the help is the root help. Exit codes: 0 done, 1 failed for a reason outside the request, 2 the request was wrong or refused, 130 interrupted by Ctrl-C, 141 output closed. The codes of the errors and their exits are one `error_codes!` table in `output.rs` (via `shared/error_codes.rs`), from which `schema` lists them.
- Ctrl-C during a run cancels it ([ADR qsu9](../../docs/adr/process-vm-architecture.md)): the code `cancelled`, exit 130, and no layer file. The `SIGINT` handler writes a byte to a pipe; a thread reads it and cancels the run's `poet_vm::Cancel`. A second Ctrl-C ends the command at once, as by default, and may leave the layer file. Unix only (`libc`); on Windows no run is made.
- Errors are one line on stderr, or `{code, message}` with either JSON switch.
- `preflight --json [-- PROGRAM]` opens and releases a temporary VM and processor. It reads no image, runs no guest and writes no files. The optional program check covers ELF structure. A dynamic interpreter still has to exist inside the eventual image. Check `no_platform` for unsupported hardware or OS, `hypervisor` for host access and the program error code for an unreadable or incompatible guest.

## Layer lifecycle

For small builds, replace `--layer PATH` with `--compact-layer PATH`. The new
layer holds 8192 entries, 8192 extents, 1 MiB of paths and 256 MiB of data.
It spills above 4 MiB. The guest aligns large anonymous mappings when space
permits and returns unused blocks without a warm reserve. A larger project
can run out of layer space sooner. Resume with `--resume-layer PATH` as usual.
This keeps the file's capacity and restores the normal memory policy.

On macOS with Apple silicon, use the signed executable and the `demo` directory from the [quick start](../../README.md#use). Run these commands from the repository root.

```sh
bin="${POET_VM:-target/debug/poet-vm}"
"$bin" preflight -- "$demo/programs/write_tree.elf"
"$bin" run --image "$demo/project.img" --layer "$demo/run.layer" -- "$demo/programs/write_tree.elf"
"$bin" run --image "$demo/project.img" --resume-layer "$demo/run.layer" -- "$demo/programs/cat.elf" out/greeting.txt
```

Keep the original image with the layer. The first run needs a fresh destination. The second reads the earlier writes and can add more. A guest that exits with a nonzero status can still complete and save its writes. A failed run or a handled cancellation leaves a fresh destination absent and an existing layer unchanged. A second interrupt forces immediate termination. Check the files before retrying.

A refreshed image needs its exact earlier base. A composed image needs every whole shared image in the original order. Repeat the same image arguments on resume. These runnable fixtures build each kind of image, read it and verify the refusal when an input is omitted.

```sh
cargo test -p poet-vm-cli --test cli a_run_over_an_image_and_its_base_with_base_and_refused_without
cargo test -p poet-vm-cli --test cli a_run_with_shared_images_with_shared_and_refused_without
```

For an image that names both, pass `--base base.img --shared root.img --shared pack.img` before the guest separator, using the paths and shared order from that build.

Tests: `tests/cli.rs`. Those that need no hypervisor (help, version, usage, the schema and its snapshot, a closed output) run on every system; a run is macOS on Apple silicon, and the binary is signed first.
- The `counts` feature ([ADR zyq4](../../docs/adr/process-vm-architecture.md)) prints the sentry's counts as `counts` in `run --json`, an object from each name to its value. The schema describes the object as optional; a normal build prints none.

## Confine the host reader on macOS

For a sealed read-only run, the [reader packager](tools/sandbox-reader.zsh) signs a copy of the release CLI with App Sandbox and Hypervisor, adding two [read-only path exceptions](https://developer.apple.com/library/archive/documentation/Miscellaneous/Reference/EntitlementKeyReference/Chapters/AppSandboxTemporaryExceptionEntitlements.html) for the image and guest program. Run from a trusted checkout on Apple silicon with `jq` in `/usr/bin`, using a private directory and stable input files.

```sh
cargo build --locked --release -p poet-vm-cli --bin poet-vm
reader=$(zsh -f crates/poet-vm-cli/tools/sandbox-reader.zsh "$demo/project.img" \
    "$demo/programs/cat.elf" "$demo/Reader.app") || exit 1
codesign --verify --strict "$demo/Reader.app" || exit 1
codesign -d --entitlements - "$reader"
"$reader" run --json --image "$demo/project.img" -- "$demo/programs/cat.elf" hello.txt
```

Run the [reader check](tests/sandbox-reader.zsh) with `zsh -f crates/poet-vm-cli/tests/sandbox-reader.zsh "$demo"` to verify the allowed read and three refusals on disposable inputs.
