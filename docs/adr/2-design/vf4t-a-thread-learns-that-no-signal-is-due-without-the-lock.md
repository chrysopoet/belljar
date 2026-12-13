+++
id = "vf4t"
title = "A thread learns of signals without the lock"
date = 2026-12-12
needs = ["srkc", "vaev", "me7t", "96dt"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "The signal word is set while a signal is due to a thread and cleared once nothing is due"
check = "test crates/belljar-linux/tests/signals.rs::the_signal_word_follows_the_slots_that_may_have_a_signal_due"
+++
# ADR vf4t: A thread learns of signals without the lock

## Context

After a call that the host answered or waited for, the sentry asks whether a signal is due for the thread before it returns to the program ([ADR vaev](../3-interfaces/vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)). The question took the sentry's lock ([ADR srkc](srkc-threads-each-on-a-vcpu-of-its-own.md)) every time, though the sentry keeps the answer for the common case in one word: `sig_check`, the thread slots to which a signal was sent or whose mask changed. A thread whose bit is clear has none due.

On carboy's cold build in a world, measured on 2026-12-12 with the counts of [ADR me7t](../6-quality/me7t-the-sentrys-counts-of-a-run-kept-by-a-profile-build.md) and the new `signal_checks`, the lock was taken 13,245 times only for that question, out of 131,961 takes (ledgerbook `belljar-step-6v-profile`, batch `20261212T110842-1de5`, cell `head`). A profile of the sentry ([ADR v64m](../6-quality/v64m-a-worlds-program-counters-sampled-for-a-profile.md)) after [ADR 96dt](../4-data/96dt-a-mapping-takes-a-new-table-block-when-too-few-tables-are-free.md) had 463 of its 6,613 samples spinning for the lock in `signal_due`, 7 %.

## Decision

1. **The sentry keeps `sig_check` in a word of its caller's as well.** `Sentry::with_signal_word(&AtomicU64)` gives the word. Each change of `sig_check`, when a signal is sent, a mask changes, or a check finds nothing due, stores it there with release ordering. The word starts as the sentry's own, 0.
2. **The sentry binary reads the word first.** `signal_due` loads it with acquire ordering. A thread whose bit is clear returns `false` without the lock. A thread whose bit is set takes the lock and asks as before.
3. **The answer is the one the lock gave.** `Sentry::signal_due` answers `false` for a clear bit too: the sentry clears `active` only when `sig_check` is 0, so a clear bit is the whole fast test. A signal sent after the word was read is the same race as one sent just after the lock was let go: a thread that then waits is cut short by the wake of ADR vaev, as before.
4. **Nothing else reads the word.** Every other question about signals stays under the lock.

### Criteria

- The lock's takes only to ask about a signal fall by at least 90 %, and the lock's takes fall.
- The lock's held and waited ticks, and the build's time, are no worse (median).
- A unit test checks that the word follows the sentry's slots. The hypervisor's signal tests and Node's opt-in test still pass.

### Results

Measured with ledgerbook on the machine of [ADR 96dt](../4-data/96dt-a-mapping-takes-a-new-table-block-when-too-few-tables-are-free.md), the machine not quiet (load average 6 to 11).

- **Takes, met, with the spreads apart.** `belljar-step-6v-profile`, batch `20261212T110842-1de5`, 5 interleaved runs of each counts build: 69 takes only to ask about a signal (64–72), against 13,245 (13,220–13,267), 99.5 % less. All takes: 118,805 against 131,961, 10 % less.
- **Held and waited ticks, within the noise.** Held: 8.30 M ticks (7.56–10.3 M) against 8.23 M (6.74–8.95 M). Waited: 24.7 M (20.3–45.0 M) against 25.3 M (18.6–26.7 M). A take for this question held the lock briefly, so the held time was not expected to fall. Less waiting was expected but is not shown on this machine.
- **The build, within the noise.** `belljar-step-6v-gate`, batch `20261212T110928-ca79`, 10 interleaved runs each, all passed: 1,411 ms (1,223–1,750) against 1,476 ms (1,222–1,743) before, and 1,826 ms (1,650–1,933) on the host.
- **Tests, met.** `the_signal_word_follows_the_slots_that_may_have_a_signal_due` in `belljar-linux`'s signal tests. The hypervisor's `tests/signals.rs` (11) and the opt-in `tests/node.rs` pass.

### Not verified

- Whether fewer takes lower the wait on a quiet machine.
- Windows and Linux behaviour: as in [ADR 96dt](../4-data/96dt-a-mapping-takes-a-new-table-block-when-too-few-tables-are-free.md), not on Windows.

## Consequences

**Positive**

- One take of the lock in ten is gone from a build, and with it the spinning of the threads that came back from the host at once.

**Negative**

- The word is a second copy of `sig_check`. The one function that sets `sig_check` keeps both, and the unit test checks that they agree.

## Alternatives considered

- **Read `sig_check` in the sentry's state without the lock.** No second copy. Rejected: the state is borrowed mutably by the thread that holds the lock, so a read from another thread would be a data race in Rust's model.
- **One flag for "any signal work" instead of a bit for each slot.** Rejected: a signal sent to one thread would send every other thread through the lock until it was delivered.
- **Ask about signals in the same take as the call's answer.** For a call the host answered, the host's answer comes after the lock was let go, so a second take, or this word, is needed.
