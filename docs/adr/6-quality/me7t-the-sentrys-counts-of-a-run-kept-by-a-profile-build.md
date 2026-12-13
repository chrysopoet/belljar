+++
id = "me7t"
title = "The sentry's counts of a run"
date = 2026-12-13
needs = ["v64m", "7mfs"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "Each count has its own name and unit, and all of them fit the result block"
check = "test crates/belljar-linux/src/counts.rs::the_names_are_unique_and_fit_the_result_block"

[[claims]]
id = "c2"
text = "A build without the counts feature keeps no count"
check = "test crates/belljar-linux/src/counts.rs::a_build_without_the_feature_keeps_nothing"

[[claims]]
id = "c3"
text = "A counts build adds to a count and keeps the largest value of a peak count"
check = "test crates/belljar-linux/src/counts.rs::a_build_with_the_feature_adds_and_keeps_the_largest"

[[claims]]
id = "c4"
text = "A counts build reports its counts in the order of the table"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_profile_build_reports_its_counts_in_the_table_order"

[[claims]]
id = "c5"
text = "A build without the counts feature reports no counts"
check = "test crates/belljar-hvf/tests/map_shift.rs::a_build_without_the_feature_reports_no_counts"

[[claims]]
id = "c6"
text = "run --json output carries the fields its schema names, and the sentry's counts appear only in a counts build"
check = "test crates/belljar-cli/tests/cli.rs::json_output_matches_the_schema_it_names"

[[claims]]
id = "c7"
text = "The schema command's output equals its reviewed snapshot"
check = "test crates/belljar-cli/tests/cli.rs::the_schema_is_the_reviewed_snapshot"
+++
# ADR me7t: The sentry's counts of a run

## Context

Each speed step of the lock and the memory code so far counted the sentry's events with a temporary patch: a diff of counters in a page of the sentry's block, read out as `PROFILE` lines on standard error. [ADR k2q7](../4-data/k2q7-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) counted the lock's share of a cold build that way, and [ADR 7mfs](../4-data/7mfs-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) counted its copies, faults and zeroing with it. The patch was applied by hand, once to each step, and it went stale: during ADR vf4t its hunk stopped applying after a signature changed, and a binary built from it was signed by hand. The counts also reached the record only as text on standard error, so ledgerbook had to parse them.

[ADR v64m](v64m-a-worlds-program-counters-sampled-for-a-profile.md) samples where the time goes, from outside the sentry. The counts say how often each event happened and how many ticks it took, from inside. The two complement each other.

The rule that work a project keeps is part of the project, with its tests (the general principles on working with AI) asks for work a project keeps to be part of the project, with tests. The counts sit inside the sentry's own code, so they belong in belljar, not in `tools/`.

## Decision

1. **A counts build keeps the sentry's counts.** It is a Cargo feature, `counts`, of `belljar-cli`, `belljar-hvf`, `belljar-linux` and `belljar-sentry`; a build is `cargo build --features counts`. The sentry counts its lock (taken, waited for, held), its faults, its zeroing, its pool blocks, its image and layer copies, its file mappings named or copied, and its level 3 tables (29 counts, the table in `belljar_linux::counts`).
2. **The names come from one table.** Every count is named by its index in `belljar_linux::counts::COUNTERS`, with its name and its unit. The sentry, the host and the schema read the same table. No event carries a number of its own.
3. **The sentry writes the counts to the result block at the run's end,** after the flag word (word 7), from word 8. The host reads them only when the flag is 1. A normal build writes the flag as 0 and no counts.
4. **`run --json` prints them as `counts`,** an object from each name to its value, only in a counts build. `belljar schema` describes the object, with each name and its unit, as an optional property. The schema is the same in both builds, and the reviewed snapshot is updated in the same change.
5. **A normal build keeps nothing.** Every count is a function that does nothing, and every tick it would read is the constant 0, so the optimiser removes them. No setting turns the counts on at run time: a build decides, so a normal run pays nothing for them and writes no zeroes.
6. **The name is not `profile`.** The word is the sampler's, in [ADR v64m](v64m-a-worlds-program-counters-sampled-for-a-profile.md), and recipebook's in the glossary. The sampler keeps `profile`; the counts are not samples, so they are not named after the sampler's word.
7. **The temporary patch is retired.** The counts of ADR 7mfs are kept in its measurement record (`measurements/belljar/step-6t`); the next counts are made by this feature.

### Criteria

- **Normal build cost:** the walk and `heap_loop` within their noise, against main, with the same setup as ADR 7mfs's measurements.
- **Output:** a counts build's `run --json` has a `counts` object with every count of the table, in its order, and it validates against `belljar schema`; a normal build's output has none.
- **Agreement with ADR 7mfs:** the counts build's counts of carboy's cold build in a world match ADR vf4t's record of the same build: 41 image copies and 633 named mappings.
- **Tests:** the table's names are unique and fit the result block; with and without the feature, the counts are kept or read as 0; the host reads a counts build's counts; the schema snapshot; the `--json` output is validated against the schema in both builds.

### Results

Measured with ledgerbook on an Apple M5 Pro, macOS 27.2, the machine not quiet (load average about 3). All runs passed.

- **Output, met.** A counts build's `run --json` carries a `counts` object with the 29 counts, in table order, and the output validates against `belljar schema`. A normal build prints none.
- **Agreement with ADR 7mfs, met.** carboy's cold build in a world, in a counts build (5 runs, median and range): image copies 41 (41–44), matching ADR vf4t's 41; image copy bytes 538,794,244 (539–816 MB), matching 539 MB; layer copies 167; image named 633 (630–633), matching 633; faults 22,983 (22,973–23,000), against 22,977; lock taken 131,952 (131,884–132,076), against 131,928. The copies that vary by run (41 to 44) have the same spread as ADR 7mfs's record.
- **Normal build cost, met within the noise.** The walk (20 runs each): 632,421 ticks (573,758–747,631) against main's 625,909 (569,240–880,167). `heap_loop 50`: 60.2 ms (54.9–116.7) against 60.6 ms (47.8–127.8). The spreads overlap in both.
- **Tests, met.** The table's names are unique and fit the result block. With the feature on, a shifted mapping is named and the counts come in table order, and threads take the lock. With it off, no counts are kept. `cargo test --workspace` passes in both builds: 479 tests without the feature, 480 with it.

### Not verified

- **Counts in a normal build.** They are compiled out; nothing reads them. The claim that the functions inline to nothing is shown by the walk and `heap_loop` being within the noise, not by reading the machine code.
- **A counts build's cost.** Its counts add ticks to the sentry's lock and faults; this ADR does not measure that cost, since the counts are for profiling, not for a speed claim.
- **Windows and Linux.** The sentry runs only on Hypervisor.framework; the counts build is checked by `crosscheck` for building and linting on those systems, not for behaviour.

## Consequences

**Positive**

- The counts come out of `run --json` and `schema`, so ledgerbook reads them directly, and the temporary patch is retired.
- A normal build pays nothing for the counts and writes no count words.
- One meaning for each word: the sampler's `profile` and the counts' name do not collide.

**Negative**

- A before-and-after comparison of a change to the counts needs the counts in both builds. Main has none until this ADR is merged, so a comparison of an earlier commit is not possible.
- A count is a sum of events, so 0 means the event did not happen in that run. `blocks_backed` counts only the blocks a fault backs, not those the loader or the sentry takes directly.
- A counts build builds the sentry again with the feature, so it takes longer to build.
- The interface was named `profile` for a time before this decision. Nothing outside belljar read that name.

## Alternatives considered

- **Keep the external patch, applied by hand to each step.** Rejected: it went stale in ADR 7mfs, and nothing tests it.
- **A profiling tool in `tools/`.** Rejected: the counters are inside the sentry's own code, so a tool outside it would have to parse or patch the sentry.
- **Counts printed as text on standard error.** Rejected: text that ledgerbook must parse, and not in the `--json` output or the schema.
- **Counts always compiled in, and turned on by a flag.** Rejected: the cost of the counts in a normal build would have to be shown, not compiled out.
- **Name the feature `sample`.** Rejected: the counts are not samples; they are event counts and their ticks.
