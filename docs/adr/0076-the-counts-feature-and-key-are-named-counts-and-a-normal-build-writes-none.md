---
number: 0076
title: "The sentry's counts are named counts, not profile: the feature, the key and the table, and a normal build writes none"
type: piece
status: Approved
date: 2026-12-12
amends: [0075]
needs: [0075]
---
# ADR 0076: The sentry's counts are named counts, not profile: the feature, the key and the table, and a normal build writes none

Approved by the owner's standing instruction of 2026-12-12 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

[ADR 0075](0075-the-sentrys-counts-of-a-run-kept-by-a-profile-build.md) named the sentry's counts `profile`: the Cargo feature, the `profile` object in `run --json`, and the module. The word has one meaning in the glossary, recipebook's recommended profile, and another in belljar, where [ADR 0070](0070-a-worlds-program-counters-sampled-for-a-profile.md) uses it for the sampler's profile of where time goes. Two meanings for one word break the glossary's rule that a term has one meaning everywhere. Review of ADR 0075 found it, and it also found that a normal build wrote the counts' zeroes to the result block on every run.

## Decision

1. **The feature is `counts`.** It replaces `profile` in `belljar-linux`, `belljar-hvf`, `belljar-cli` and `belljar-sentry`. A build is `cargo build --features counts`.
2. **The `run --json` key is `counts`.** The object, the schema's optional property, and the schema's description use the name.
3. **The Rust names follow.** The module is `belljar_linux::counts`, the result type is `belljar::Counts` with `belljar::Count` for each count, and the host's table is re-exported as `belljar_hvf::COUNT_NAMES`. ADR 0070's `sample::Profile` and `last_profile` keep their names: they are the sampler's, not the counts'.
4. **A normal build writes no counts.** The sentry writes the flag word (0 in a normal build) and writes the counts only when the feature is on, so a normal run does not write the zeroes either. Everything else in ADR 0075 stands: the table, the words of the result block, the schema and the output.

### Criteria

- The workspace builds, is clippy-clean with warnings as errors, and its tests pass, both without the feature and with `--features counts`.
- The reviewed schema snapshot changes only in the renamed key and description.
- The counts of carboy's cold build in a world are unchanged (ADR 0074's record).
- A normal build's walk and `heap_loop` are within the noise against main, as in ADR 0075.

### Results

Measured with ledgerbook on an Apple M5 Pro, macOS 27.2, the machine not quiet. All runs passed.

- **Tests and lint, met.** Clippy is clean with warnings as errors, in both feature states. `cargo test --workspace` passes: 479 tests without the feature, 480 with `--features counts`. The schema snapshot's diff is only the key and its description.
- **Counts unchanged, met.** The renamed counts build, `belljar-step-6u-profile`, batch `20261212T102810-765b`, 5 runs: 41 image copies, 167 layer copies, 633 named mappings, 22,980 faults, 131,968 lock takes. These are ADR 0074's record.
- **Normal build cost, met within the noise.** The walk (`belljar-step-6u-walk`, batch `20261212T102844-6b6a`, 20 runs each): 626,101 ticks (575,185–793,792) against main's 615,326 (573,518–707,968), 1.7 % higher with overlapping spreads. `heap_loop 50` (`belljar-step-6u-heap`, batch `20261212T102839-a987`): 60.5 ms against 60.5 ms.

### Not verified

- The walk's 1.7 % median difference is within the noise, but it is in the same direction as ADR 0074's 3–4 % in two batches. The two are not separated by these runs.
- Windows and Linux behaviour: the rename is portable code, checked by `crosscheck` for building and linting, not for behaviour.

## Consequences

**Positive**

- One meaning for each word: the glossary's `Profile` is not used for the counts.
- A normal run writes no count words at all.

**Negative**

- The interface is renamed before any user has it: `schema` and `run --json` change their optional key. This is a breaking change under ADR 0075's terms (no product is public, so no version is needed, see the product's principles).
- The approved ADR 0075 keeps its own name in its title and file name. Its text names the old words; this ADR is the record of the change.

## Alternatives considered

- **Keep `profile` and add a belljar glossary term for it.** Rejected: the word would still have two meanings in the same repository, and the sampler of ADR 0070 uses it in its own sense.
- **Name the feature after the sampler's word, `sample`.** Rejected: the counts are not samples; they are event counts and their ticks.

## Open questions

None.
