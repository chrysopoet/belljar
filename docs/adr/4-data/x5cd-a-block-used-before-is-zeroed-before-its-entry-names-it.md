+++
id = "x5cd"
title = "A block used before is zeroed first"
date = 2026-12-11
needs = ["p3p8", "srkc", "pae9"]
amends = ["p3p8"]
supersedes = []

[[claims]]
id = "c1"
text = "A write made by one thread while another thread backs a used block is kept, and no write is lost"
check = "test crates/belljar-hvf/tests/threads.rs::a_write_into_a_block_another_thread_is_backing_is_kept"

[[claims]]
id = "c2"
text = "A block that was in use is handed out again marked as needing zeroing"
check = "test crates/belljar-linux/src/pool.rs::a_block_used_before_is_zeroed_when_handed_out_again"
+++
# ADR x5cd: A block used before is zeroed first

## Context

[ADR nefy](../8-process/nefy-what-phase-3-still-needs-the-cargo-build-gate-is-not-met.md) left the cargo build gate failing about one run in ten, with `rustc` refusing what looked like a wrong command line, and recommended finding the cause before anything else. Found on 2026-12-11, in this order:

- **It is not the command line.** The panic `this long-format option was given no name` is in getopts' `OptGroup::long_to_short`, which panics when one of the program's own option definitions has an empty short and long name. The other failure, `multiple input filenames provided (first two filenames are `` and ``)`, has empty strings in place of arguments. Both are memory of `rustc` that reads as zero.
- **The strings `execve` writes are intact.** A check of the new stack's strings at each of the process's next 3,000 calls never fired in 7 failing runs out of 40; nor did a check that each copy of a mapped file reads back as its source, in 6 failing runs out of 30.
- **The sentry's tables and pool agree.** A log of every block taken, freed, shared, copied and unmapped, and of every call, read after a failing run, showed no block of the failing process taken, freed or zeroed by another, and an audit at every entry to the sentry found no block mapped that the pool counted free. A check that every walk of the tables is of the calling vCPU's space never fired.
- **The zeros are in the heap, and appear after the process starts its threads.** A copy of the failing `rustc`'s heap and stack, taken at the same call in a failing and a passing run, differs in noise only at its first `clone3`, and at the first write of the panic has 2,088 zero bytes at `0x6ff1620000` where the passing run holds the vector of its arguments.
- **The cause.** That address is in a 2 MiB block that `rustc`'s second thread touched first. `back_as` took a block the pool had handed out before, wrote the table entry, and then zeroed the 2 MiB through the program's address. Once the entry is written, every vCPU of the space reaches the block without a fault, so the first thread's writes into the block during the zeroing (tens of microseconds) were zeroed after it made them. Only a block used before is zeroed, which is why the experiments of ADR nefy that never reused a block, or leaked freed ones, gave no failure, and why a quarantine of freed blocks did not help.

## Decision

1. **A block used before is zeroed through the physmap, then a barrier, then its entry is written.** No thread can reach the block until it holds only zeroes. The physmap is the pool mapped for the sentry in every space ([ADR pae9](../3-interfaces/pae9-processes-vfork-wait4-and-an-address-space-each.md)); the staging block of `execve` and the copies of `fork` are already zeroed or written there before any entry names them. This amends [ADR p3p8](../2-design/p3p8-program-memory-backed-on-first-touch.md)'s backing on first touch.
2. **The gate's reliability criterion is 100 runs of 100**, as ADR nefy set it.

### Results

Measured on 2026-12-11 on the Apple M5 Pro.

| Measure | Result | Where |
|---|---|---|
| `threads race 2000` (the first thread backs a used block while the second writes its end), 3 runs each | before: 1,050, 1,048 and 1,059 of 2,000 writes lost; after: 0, 0 and 0 | `cargo test`, not a ledgerbook measurement |
| carboy's cold build in a world, 100 runs, spec `measurements/belljar/step-6c/carboy.toml` | **100 of 100 passed** (ADR nefy: 17 to 20 of 20); wall time median 1,993 ms (1,923 to 2,752), against 1,940 ms in ADR bzad's 20 runs | ledgerbook `belljar-step-6c-carboy`, batch `20261211T080134-3de2` |
| `heap_loop 50` (fifty rounds of mapping, touching and freeing 56 MiB, so each round after the first backs 28 blocks used before), release, before (main) and after, 20 runs each, interleaved, spec `measurements/belljar/step-6c/heap.toml` | before median 163.7 ms (147.5 to 202.8), after 154.0 ms (146.2 to 235.3): within the noise | ledgerbook `belljar-step-6c-heap`, batch `20261211T081037-b11a` |

### Tests

- `tests/threads.rs` of `belljar-hvf`, `a_write_into_a_block_another_thread_is_backing_is_kept`: the `race` case of `threads.c`, 2,000 rounds, each with a block used before. It fails before the decision (about half the writes lost) and passes after.

Checked: `cargo fmt`, `clippy -D warnings`, `cargo test --workspace` (48 test binaries pass), crosscheck on Linux (arm64, tests run) and Windows (build, lint, tests under Wine).

Not verified: Windows behaviour (the Wine run does not run the sentry, which needs Hypervisor.framework).

## Consequences

- The cargo build gate no longer loses memory to a thread's first touch: 100 builds in 100 pass, which meets ADR k2q7's first criterion. Its speed against the host is the next work.
- The zeroing costs what it did: the same `dc zva` over the same 2 MiB, through another address; `heap_loop` is the same within the noise.
- What ADR k2q7 recorded as eleven experiments on block reuse is explained; none of them is kept.

## Alternatives considered

- **Zero through the program's address with the entry not yet valid.** The sentry has no mapping of the program's address without the entry; it would need a second, temporary one.
- **Make the other threads wait while a block is backed.** Every thread of the space would have to stop on each first touch, for no gain over zeroing before the entry.
- **Hand out only blocks never used, or zeroed by the host.** Shown to hide the failure (ADR nefy), at the cost of the memory a world gives back and takes again.
