---
number: 0057
title: "Every JSON output and error is checked against the schema"
type: piece
status: Approved
date: 2026-12-11
amends: []
needs: [0054]
---
# ADR 0057: Every JSON output and error is checked against the schema

Approved by the owner on 2026-12-11, after it was built and verified.

## Context

The command-line rules say that every `--json` output and every JSON error a test produces is validated against its schema. belljar's tests checked a few required keys by hand ([ADR 0054](0054-the-commands-exit-codes-its-layer-and-its-groups-of-tests.md)), so a key the schema does not name, a wrong type, or a code missing from the list passed. The deferred ADR 0055 listed this second, with the validator to choose.

What the others use, read on 2026-12-11: ledgerbook, recipebook, ampoule, sequester, workroom and proportion each have `jsonschema = "0.64"` as a dev-dependency of their command for this check.

The schema also allowed any key it does not name (no `additionalProperties`), so a validator could not catch a key added to the output without the schema.

## Decision

1. **The `jsonschema` crate, 0.64, as a dev-dependency of `belljar-cli` only,** with default features off: they fetch remote schemas over the network, which the check never needs. The same crate and version as the other products, so the project has one validator.
2. **Every `--json` outcome and every JSON error a test reads is checked.** The tests read them through two helpers, `stdout_json` and `stderr_json`. Each takes its part of the schema from `belljar schema`, the real output and not a copy, and fails with every error the validator names.
3. **The schema allows no key it does not name** in the `run` outcome, its read set, and an error (`additionalProperties: false`). The output does not change. The schema now says exactly what the command prints, and the snapshot shows the change.
4. **A test shows the validator refuses** an outcome without its status, an outcome or read set with a key the schema does not name, and an error with a code the schema does not list or a key it does not name.

### Verification

| Claim | Test | Result |
|---|---|---|
| Every `--json` outcome and JSON error in the tests is valid against `belljar schema` | the 19 tests of `tests/cli.rs`, through `stdout_json` and `stderr_json` | pass |
| The check catches a key the schema does not name | `run_json` with a stray key added, run on 2026-12-11 | `json_output_matches_the_schema_it_names` failed with "Additional properties are not allowed ('stray' was unexpected)"; restored |
| The validator refuses what the command never prints | `the_schema_refuses_what_the_command_never_prints` | pass |
| The schema change is in the snapshot | `the_schema_is_the_reviewed_snapshot` | pass, three lines added |
| What ships is unchanged; the test build grows | `cargo tree -p belljar-cli -e normal` and `-e normal,dev`, before and after | shipped 17 → 17; test build 24 → 75 crates |

### A second version in the test build

`jsonschema` brings `syn` 2 (through `strum_macros`) and `syn` 3 (through `serde_derive` and `ref-cast-impl`) into the test build. The dependency rules call a second version a defect to fix or a decision to record. belljar cannot pick the versions inside jsonschema's own tree, and none of it ships, so this ADR records it. It goes when jsonschema's dependencies move to one `syn`.

## Consequences

- A change to the output's shape that the schema does not describe fails a test.
- A test build is longer the first time, by the 51 crates the validator brings. Nothing that ships changes.

## Alternatives considered

- **Keep the hand-written key checks.** They miss types, extra keys and codes. Rejected, as the rules ask for validation.
- **`jsonschema` 0.65.** The newer release, but a second version across the project's products for one job. Rejected until the products move together.
- **`boon`, another validator.** Fewer crates, but a second validator in the project for the same job. Rejected.
- **Default features.** They bring an HTTP client to resolve remote references, which the schema does not have. Rejected.

## Open questions

None.
