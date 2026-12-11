# belljar-cli

The `belljar` command: an adapter over the core and `belljar-hvf`. It parses arguments, runs, and prints.

- `belljar run --image PATH [--layer PATH] [--json] -- PROGRAM [ARGS]`: the program's output on stdout; its status is in the `--json` outcome and on stderr, and belljar exits 0 when the run completed. With `--layer`, the program's writes are kept in a new carboy layer at that path ([ADR 0023](../../docs/adr/0023-step-4c-a-world-writes-a-layer-and-spills.md)); a file already there is refused, never replaced ([ADR 0054](../../docs/adr/0054-the-commands-exit-codes-its-layer-and-its-groups-of-tests.md)); without it, the world is read-only.
- `belljar schema`: JSON Schema of the `run` output and of the errors with every code. `belljar` reads no structured input (an image and a program file), so the schema has no `input` part. Its snapshot is `tests/snapshots/schema.json`; a change to the interface changes that file in the same change.
- Every command takes `--help`/`-h` and `--version`/`-V` before its own `--`; the help is the root help. Exit codes: 0 done, 1 failed for a reason outside the request, 2 the request was wrong or refused, 130 interrupted by Ctrl-C, 141 output closed. The codes of the errors and their exits are one table in `main.rs` (`row`), from which `schema` lists them.
- Ctrl-C during a run cancels it ([ADR 0056](../../docs/adr/0056-a-run-can-be-cancelled-ctrl-c-is-exit-130-and-leaves-no-layer.md)): the code `cancelled`, exit 130, and no layer file. The `SIGINT` handler writes a byte to a pipe; a thread reads it and cancels the run's `belljar::Cancel`. A second Ctrl-C ends the command at once, as by default, and may leave the layer file. Unix only (`libc`); on Windows no run is made.
- Errors are one line on stderr, or `{code, message}` with `--json`.

Tests: `tests/cli.rs`. Those that need no hypervisor (help, version, usage, the schema and its snapshot, a closed output) run on every system; a run is macOS on Apple silicon, and the binary is signed first.
