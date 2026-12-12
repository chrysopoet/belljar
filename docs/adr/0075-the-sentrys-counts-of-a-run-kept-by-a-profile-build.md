---
number: 0075
title: "The sentry's counts of a run, kept by a profile build and printed in run --json"
type: piece
status: Approved
date: 2026-12-12
amends: []
needs: [0070, 0074]
---
# ADR 0075: The sentry's counts of a run, kept by a profile build and printed in run --json

Approved by the owner's standing instruction of 2026-12-12 to approve belljar's ADRs with the recommended options, after it was built and verified.

## Context

Each speed step of the lock and the memory code so far counted the sentry's events with a temporary patch: a diff of counters in a page of the sentry's block, read out as `PROFILE` lines on standard error. [ADR 0053](0053-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) counted the lock's share of a cold build that way, and [ADR 0074](0074-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) counted its copies, faults and zeroing with it. The patch was applied by hand, once to each step, and it went stale: during ADR 0074 its hunk stopped applying after a signature changed, and a binary built from it was signed by hand. The counts also reached the record only as text on standard error, so ledgerbook had to parse them.

[ADR 0070](0070-a-worlds-program-counters-sampled-for-a-profile.md) samples where the time goes, from outside the sentry. The counts say how often each event happened and how many ticks it took, from inside. The two complement each other.

The rule that work a project keeps is part of the project, with its tests (the general principles on working with AI) asks for work a project keeps to be part of the project, with tests. The counts sit inside the sentry's own code, so they belong in belljar, not in `tools/`.

## Decision

1. **A profile build keeps the sentry's counts.** It is a Cargo feature, `profile`, of `belljar-cli` and of `belljar-hvf`, which passes it to the sentry's build. The sentry counts its lock (taken, waited for, held), its faults, its zeroing, its pool blocks, its image and layer copies, its file mappings named or copied, and its level 3 tables (29 counts, the table in `belljar-linux`'s `profile` module).
2. **The names come from one table.** Every count is named by its index in `belljar_linux::profile::COUNTERS`, with its name and its unit. The sentry, the host and the schema read the same table. No event carries a number of its own.
3. **The sentry writes the counts to the result block at the run's end,** after the flag word (word 7), from word 8. The host reads them only when the flag is 1.
4. **`run --json` prints them as `profile`,** an object from each name to its value, only in a profile build. `belljar schema` describes the object, with each name and its unit, as an optional property. The schema is the same in both builds, and the reviewed snapshot is updated in the same change.
5. **A normal build keeps nothing.** Every count is a function that does nothing, and every tick it would read is the constant 0, so the optimiser removes them. No setting turns the counts on at run time: a build decides, so a normal run pays nothing for them.
6. **The temporary patch is retired.** The counts of ADR 0074 are kept in its measurement record (`measurements/belljar/step-6t`); the next counts are made by this feature.

### Criteria

- **Normal build cost:** the walk and `heap_loop` within their noise, against main, with the same setup as ADR 0074's measurements.
- **Output:** a profile build's `run --json` has a `profile` object with every count of the table, in its order, and it validates against `belljar schema`; a normal build's output has none.
- **Agreement with ADR 0074:** the profile build's counts of carboy's cold build in a world match ADR 0074's record of the same build: 41 image copies and 633 named mappings.
- **Tests:** the table's names are unique and fit the result block; with and without the feature, the counts are kept or read as 0; the host reads a profile build's counts; the schema snapshot; the `--json` output is validated against the schema in both builds.


### Results

Measured with ledgerbook on an Apple M5 Pro, macOS 27.2, the machine not quiet (load average about 3). All runs passed.

- **Output, met.** A profile build's `run --json` carries a `profile` object with the 29 counts, in table order, and the output validates against `belljar schema` (`json_output_matches_the_schema_it_names`, which also checks that a normal build prints none).
- **Agreement with ADR 0074, met.** carboy's cold build in a world, in a profile build (`belljar-step-6u-profile`, batch `20261212T101811-591d`, 5 runs):

  | count | this ADR, median (range) | ADR 0074's record |
  |---|---|---|
  | image copies | 41 (41–44) | 41 |
  | image copy bytes | 538,794,244 (539–816 MB) | 539 MB |
  | layer copies | 167 | 167 |
  | image named | 633 (630–633) | 633 |
  | faults | 22,983 (22,973–23,000) | 22,977 |
  | lock taken | 131,952 (131,884–132,076) | 131,928 |

  The copies that vary by run (41 to 44) are the same run to run as ADR 0074's record, with the same spread.
- **Normal build cost, met within the noise.** The walk (`belljar-step-6u-walk`, batch `20261212T101848-7120`, 20 runs each, main against the change): 632,421 ticks (573,758–747,631) against 625,909 (569,240–880,167). `heap_loop 50` (`belljar-step-6u-heap`, batch `20261212T101904-4bae`): 60.2 ms (54.9–116.7) against 60.6 ms (47.8–127.8). The spreads overlap in both.
- **Tests, met.** The table's names are unique and fit the result block. With the feature on, a shifted mapping is named and the counts come in table order, and threads take the lock. With it off, no counts are kept. `cargo test --workspace` passes in both builds: 479 tests without the feature, 480 with it.



### Not verified

- **Counts in a normal build.** They are compiled out; nothing reads them. The claim that the functions inline to nothing is shown by the walk and `heap_loop` being within the noise, not by reading the machine code.
- **A profile build's cost.** Its counts add ticks to the sentry's lock and faults; this ADR does not measure that cost, since the counts are for profiling, not for a speed claim.
- **Windows and Linux.** The sentry runs only on Hypervisor.framework; the profile build is checked by `crosscheck` for building and linting on those systems, not for behaviour.


## Consequences

**Positive**

- The counts come out of `run --json` and `schema`, so ledgerbook reads them directly, and the temporary patch is retired.
- A normal build pays nothing for the counts (Results).

**Negative**

- A before-and-after comparison of a change to the counts needs the counts in both builds. Main has none until this ADR is merged, so a comparison of an earlier commit is not possible; ADR 0074's switch in the patch, which made main count, is not kept.
- A count is a sum of events, so 0 means the event did not happen in that run. `blocks_backed` counts only the blocks a fault backs, not those the loader or the sentry takes directly.
- A profile build builds the sentry again with the feature, so it takes longer to build.

## Alternatives considered

- **Keep the external patch, applied by hand to each step.** Rejected: it went stale in ADR 0074, and nothing tests it.
- **A profiling tool in `tools/`.** Rejected: the counters are inside the sentry's own code, so a tool outside it would have to parse or patch the sentry.
- **Counts printed as `PROFILE` lines on standard error.** Rejected: text that ledgerbook must parse, and not in the `--json` output or the schema.
- **Counts always compiled in, and turned on by a flag.** Rejected: the cost of the counts in a normal build would have to be shown, not compiled out. Measured in the Criteria, a build that compiles them out needs no such proof.
- **Counts with a run-time flag in the normal build.** Rejected for the same reason: the code would be compiled and checked on every run.

## Open questions

None.
