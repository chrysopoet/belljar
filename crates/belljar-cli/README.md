# belljar-cli

The `belljar` command: an adapter over the core and `belljar-hvf`. It parses arguments, runs, and prints.

- `belljar run --image PATH [--json] -- PROGRAM [ARGS]`: the program's output on stdout, its status as exit code when it runs; `--json` prints the outcome.
- `belljar schema`: JSON Schema of the `run` output, the error codes, and the input. Its snapshot is `tests/snapshots/schema.json`; a change to the interface changes that file in the same change.
- Exit codes: 0 done, 1 failed for a reason outside the request, 2 the request was wrong or refused, 141 output closed.
- Errors are one line on stderr, or `{code, message}` with `--json`.

Tests: `tests/cli.rs`, run through the signing script.
