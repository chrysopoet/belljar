+++
id = "qsu9"
title = "The command's help, version and exit codes"
date = 2026-12-11
needs = ["rncn", "x5cd"]
amends = ["rncn"]
supersedes = []

[[claims]]
id = "c1"
text = "Help answers for every command, and a help flag after the separator belongs to the program"
check = "test crates/belljar-cli/tests/cli.rs::every_command_takes_help_and_a_help_after_the_separator_is_the_programs"

[[claims]]
id = "c2"
text = "Version answers for every command"
check = "test crates/belljar-cli/tests/cli.rs::every_command_takes_version"

[[claims]]
id = "c3"
text = "The schema command refuses an argument, with a usage error and exit 2"
check = "test crates/belljar-cli/tests/cli.rs::schema_refuses_an_argument"

[[claims]]
id = "c4"
text = "A closed standard output ends the command with exit 0 or 141, never a panic"
check = "test crates/belljar-cli/tests/cli.rs::a_closed_output_is_exit_141"

[[claims]]
id = "c5"
text = "A program file that cannot be read is refused with its own code"
check = "test crates/belljar-cli/tests/cli.rs::a_missing_program_is_refused_with_its_own_code"

[[claims]]
id = "c6"
text = "A layer file that exists is refused with its own code, and its bytes are left unchanged"
check = "test crates/belljar-cli/tests/cli.rs::a_layer_that_exists_is_refused_and_not_truncated"

[[claims]]
id = "c7"
text = "Every platform refuses a layer file that exists and leaves it as it was"
check = "test crates/belljar-hvf/tests/hypervisor.rs::the_platform_passes_the_contract"

[[claims]]
id = "c8"
text = "The table of error codes, the schema's list and the exits agree, and each error exits 1 or 2 (cancelled exits 130)"
check = "test crates/belljar-cli/src/main.rs::the_codes_of_the_table_are_the_schemas_list"
+++
# ADR qsu9: The command's help, version and exit codes

## Context

A review of belljar against the command-line, error and testing rules, on 2026-12-11, read the code and found where the command did not follow them. Each finding below was checked against the code.

- **`--help` was refused after a command's name** (`belljar run --help`), and `--version` was refused after `run`. Fixed for `--help` in a small change (belljar #53); `--version` was still open.
- **`schema` ignored any argument** and `run` could not be told from a request with a stray word.
- **Closed output was a panic, not exit 141.** `println!` panics when a pipe is closed, so `belljar schema | head -1` could exit 101.
- **A program file that cannot be read was reported as `not_aarch64_program`**, which names another cause.
- **`exit_of` ended in `_ => 1`,** so a new error got exit 1 without anyone choosing it. The list of codes in `schema` was typed by hand, next to a second list in `code()`.
- **`--layer PATH` truncated a file that was there.** carboy's `LayerFile::create_in` calls `File::create`, so `belljar run --layer notes.txt` destroyed `notes.txt`. The rules say a command never destroys data without a confirmation, and refuses a name already taken with exit 2.
- **The command's help, usage and schema tests ran only on macOS on Apple silicon,** because the whole test file was gated on the hypervisor, though only the runs need it.
- **No test had a group.** Two ignored tests in `belljar-hvf` and two in `belljar-linux` named none. The two in `belljar-linux` (`tests/cost.rs`) read an unpinned file, passed silently when it was missing, and printed timings that no ledgerbook run recorded.
- **The README of the command said** that the status is the exit code, that `schema` prints an input, and that 141 is an exit; the help did not list 141.

One claim of the review was wrong: a missing image is already `image_unreadable`, exit 2 (`a_missing_image_is_refused_with_its_code_and_exit_2`). The `host` error it found is for a world with no image at all, which the command cannot make.

## Decision

1. **`--help`/`-h` and `--version`/`-V` answer for every command,** before the command's own `--`. After `--` they belong to the program.
2. **`schema` takes no argument,** other than `--json`, which changes nothing since its output is always JSON. Any other is a usage error.
3. **Output goes through one function.** A closed standard output is exit 141 for every command that prints, the schema and the help included.
4. **Two errors of their own:** `ProgramUnreadable` (code `program_unreadable`, exit 2) for a program file that cannot be read, and `LayerExists` (code `layer_exists`, exit 2) for a layer file that is there.
5. **A run makes its layer, and never replaces a file.** `belljar-hvf` refuses a path that exists (a file, a link, a folder) before it maps anything, and leaves it as it was. No `--force` or `--yes`: the layer is an output of one run, and the user removes the old one. This amends ADR rncn, which says a failed run leaves no layer file, and does not say what a name already taken does. carboy's own `create_in` is not changed: another product decides how it treats a path it is given.
6. **One table for errors.** `row(&Error) -> (code, exit)` is an exhaustive match, so an error without a row does not compile. `CODES` lists the codes, the usage error first, and the schema's list is generated from it. A test builds one of each error and checks that `CODES`, the table and the schema agree, and that each exit is 1 or 2.
7. **The tests that need no hypervisor run on every system.** Help, version, usage, the schema and its snapshot, a missing program and a closed output run on Linux and Windows as well. A run stays on macOS on Apple silicon.
8. **Every test is in a group, stated in the README of the crate that owns it.** The tests that are not ignored are the local 5-minute group. The two ignored tests of `belljar-hvf` run in the local 30-minute group, name what they need when it is missing, and now carry the reason in their `#[ignore]`. **`tests/cost.rs` is deleted:** it measured outside ledgerbook, from an unpinned file, and passed when the file was missing; the per-call costs are recorded by the specs of `measurements/belljar/` (steps 5k to 5q), through ledgerbook.
9. **The README says what the code does:** the status is in the outcome, not the exit code; `schema` has no `input` part because the command reads no structured input (an image and an executable are not formats the schema describes).

### Verification

| Claim | Test | Result |
|---|---|---|
| `--help`, `-h`, `--version`, `-V` answer after any command, and after `--` belong to the program | `every_command_takes_help_and_a_help_after_the_separator_is_the_programs`, `every_command_takes_version` | pass |
| `schema` refuses an argument, in JSON with `--json` | `schema_refuses_an_argument` | pass |
| An unreadable program is `program_unreadable`, exit 2 | `a_missing_program_is_refused_with_its_own_code` | pass |
| A layer that exists is refused (`layer_exists`, exit 2) and its bytes are unchanged | `a_layer_that_exists_is_refused_and_not_truncated` | pass |
| Every platform refuses a layer file that exists, and leaves it | `check_platform_contract`, run on the hypervisor by `tests/hypervisor.rs` and `tests/ring.rs` | pass |
| A closed output is exit 141, or a clean 0 when the write came first, never a panic | `a_closed_output_is_exit_141` | pass |
| The table, `CODES` and the schema agree | `the_codes_of_the_table_are_the_schemas_list` | pass |
| The schema is the reviewed snapshot (two codes added) | `the_schema_is_the_reviewed_snapshot` | pass |

The README and help text are checked by `linkcheck` and by reading, not by a test.

### Not done, and why

- **Exit 130 and a partial layer after Ctrl-C.** The command has no signal handling, and Rust's standard library cannot catch Ctrl-C. A handler needs a dependency (`libc` or a signal crate) or hand-written system-call declarations, and the layer file is made before the run, so an interrupted run leaves it. The recommended fix is a handler that removes the layer file and exits 130. It is a decision about a dependency, so it is in the deferred ADR, not made here.
- **The `--json` output checked against its schema by a validator.** The test checks the required keys by hand. A real check needs a validating library as a test dependency, which the rules say to ask for. In the deferred ADR.
- **Hot-path measurement of belljar #46,** which moved `wake_waiters` into the call path and was recorded as "not on a call's path". In the deferred ADR, as a measurement to make.

## Consequences

- A script that matches belljar's exit codes sees two new codes, both 2: breaking, and named so in the commit.
- `belljar run --layer` over an existing file fails where it used to destroy it. A script that reused a layer path removes it first. The measurement scripts of this repository do (`prepare.sh`).
- The deleted `cost.rs` is a loss of a way to time calls on the host. ADRs 0023 and 0024 name it as a method; their results stand.

## Alternatives considered

- **`--force` to replace a layer.** A flag for destroying a file is a second way to do what `rm` does. Rejected.
- **`O_EXCL` in carboy's `create_in`.** It closes the gap between the check and the creation, but changes another product for one caller's rule. The gap is a race with another process writing the same path, which the command does not defend against. Rejected for now; a note for carboy's owner if it matters.
- **Move `cost.rs` to a ledgerbook spec.** The per-call costs already have specs, and `cost.rs` measures the host, not a world. Rejected.
- **A `--help` for each command, apart from the root help.** There are two commands; the root help covers both. Rejected.
