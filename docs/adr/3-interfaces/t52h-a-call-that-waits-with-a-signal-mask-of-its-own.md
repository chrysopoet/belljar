+++
id = "t52h"
title = "A call that waits with its own mask"
date = 2026-12-11
needs = ["vaev", "synu", "ta8g", "2f5m"]
amends = ["vaev", "synu", "ta8g"]
supersedes = []

[[claims]]
id = "c1"
text = "A suspend keeps the wait's mask, so a signal that mask blocks does not end it, and a signal it lets through ends it with EINTR"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_and_the_handlers_return_gives_the_old_mask_back"

[[claims]]
id = "c2"
text = "The handler of a signal that ends a suspend runs with the wait's mask and its own signal, and the thread's own mask comes back when the handler returns"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_and_the_handlers_return_gives_the_old_mask_back"

[[claims]]
id = "c3"
text = "A signal already pending that the wait's mask lets through ends a suspend at once with EINTR"
check = "test crates/belljar-linux/tests/signals.rs::sigsuspend_with_a_signal_its_mask_lets_through_ends_at_once"

[[claims]]
id = "c4"
text = "A wait mask of the wrong size is refused with EINVAL and an unreadable one with EFAULT, and a poll with a mask that returns with nothing due leaves the thread's own mask back"
check = "test crates/belljar-linux/tests/signals.rs::a_wait_mask_is_checked_and_given_back_when_the_call_returns_with_no_signal"

[[claims]]
id = "c5"
text = "A program's suspend with a mask is ended by a thread's signal and by a child's end, and it prints the output the program expects"
check = "test crates/belljar-hvf/tests/signals.rs::sigsuspend_waits_with_its_mask_until_a_signal_or_a_childs_end_as_a_shells_wait_does"
+++
# ADR t52h: A call that waits with its own mask

## Context

[ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md) gave a world signals: actions, masks, a handler's frame and `rt_sigreturn`, and a wait that a signal cuts short. Three calls take a signal mask for the length of their wait, and none was answered so:

- `rt_sigsuspend(mask, size)` (call 133) was not answered at all. A world ended with `unknown_call` at a shell's `wait` for its background commands, found on 2026-12-11 with dash from the Node root of step 6h: `sh -c 'sleep 0.3 & wait'`. dash blocks every signal, then waits in `rt_sigsuspend` with its old mask until `SIGCHLD` or a trapped signal; bash does the same.
- `ppoll` ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)) and `epoll_pwait` and `epoll_pwait2` ([ADR ta8g](ta8g-node-runs-epoll-event-counters-and-a-jits-cache-instructions.md)) read their mask argument as if it were none.

On Linux each of these puts the mask in place of the thread's for the wait. When the call returns with no signal to deliver, the thread's own mask comes back. When a signal ends it, the handler runs with the call's mask and the signal's, and its frame keeps the thread's own mask, which `rt_sigreturn` gives back. Without that, a signal the program blocks outside the wait is either never taken in it, or is still unblocked after it.

## Decision

1. **A wait mask, kept for the thread.** `with_wait_mask` runs a call with the mask the program gives in place of the thread's own. The thread's own is kept in its signal state (`ThreadSignals::saved`) until the call returns. A call asked again after a wake finds it kept already, so a wait that wakes many times keeps the first.
2. **Given back at the return, or kept in the frame.** When the call returns and no signal is due, the thread's own mask comes back at once. When one is due, `Sentry::deliver` writes the kept mask into the handler's frame, and the handler runs with the call's mask, its action's and its signal, as on Linux. When the signal that was due is ignored by then, `deliver` gives the mask back itself.
3. **`rt_sigsuspend`** waits with its mask until a signal ends the wait. It waits as a `poll` with no limit waits ([ADR synu](synu-a-poll-that-waits-for-a-pipe.md)): a change of a pipe wakes it, and the call is asked again and waits again. Its only answer is `EINTR`. A size other than 8 is `EINVAL`, a mask the program cannot read `EFAULT`.
4. **`ppoll`, `epoll_pwait` and `epoll_pwait2`** use their masks the same way. A mask of 0 changes nothing, as before; a mask with a size other than 8 is `EINVAL`, as on Linux.
5. **What both signals pending at once gives is the program's.** A child that ends right after it signals its parent raises `SIGCHLD` in its `exit_group` ([ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md), [ADR vaev](vaev-signals-delivered-at-a-call-and-interrupting-a-wait.md)), often before the parent's wait has resumed on its vCPU. dash then takes its trapped signal and reaps the child together, and `wait` gives the child's status (0), where Linux usually gives 138 for `SIGUSR1`. Both are what Linux allows; with the child going on after its signal, a world gives 138 as Linux does (checked by hand on 2026-12-11, 3 runs each).

### Results

Measured with ledgerbook on 2026-12-11 on the machine of [ADR 2f5m](2f5m-64-processes-and-a-table-of-them-apart-from-the-sentry.md), load average 2.0 to 2.8. The specs are in the organisation's `measurements/belljar/step-6l`. The before is ADR 2f5m's code (`2c0144b`), built in a worktree.

| Measure | Result | Batch |
|---|---|---|
| A shell starts 20 background commands and waits for them (`true &` 20 times, then `wait`), the whole command: in a world, against `docker run` of the same root, 10 runs each | world 31.9 ms (29.5 to 35.0), Docker 136.1 ms (129.8 to 141.4); before, a world stopped at the shell's `wait` | `20261211T210922-66d5` |
| Node starting and printing, whose event loop waits in `epoll_pwait`: after against before, release | 51.8 ms against 51.3 ms: within the noise | `20261211T210943-d8f5` |
| 20 commands at once from Node: after against before | 63.7 ms against 66.4 ms: within the noise | `20261211T210943-d8f5` |

### Tests

- `tests/signals.rs` of `belljar-linux`: `rt_sigsuspend` waits for ever with its mask, a signal blocked in it leaves it waiting, one it lets through ends it as `EINTR`, the frame keeps the thread's own mask, the handler runs with the call's and its signal, and `rt_sigreturn` gives the thread's own back; a signal pending and blocked before the call ends it at once; `EINVAL` and `EFAULT`; a `ppoll` with a mask and no wait gives the thread's mask back.
- `tests/signals.rs` of `belljar-hvf`, on the hypervisor: a program blocks `SIGUSR1` and `SIGCHLD`, waits in `rt_sigsuspend` with neither blocked, and is ended once by a thread's `SIGUSR1` and once by a child's end, each time with its handler run, `EINTR`, and its own mask back.
- `tests/node.rs` of `belljar-hvf` (opt-in, local 30-minute group) gains a shell's `wait` for two background commands. Ran on 2026-12-11: passed.

Not verified: Linux's and Windows' behaviour.

## Consequences

- A shell's `wait`, `wait $!` and a `trap` during a wait run in a world: a harness's shell can start commands in the background and wait for them.
- Each thread's signal state holds 16 bytes more.
- A program that gave `ppoll` or `epoll_pwait` a mask with a wrong size, which a world answered before, is now refused as Linux refuses it.

## Alternatives considered

- **`rt_sigsuspend` alone.** It is what the shell needs, but `ppoll` and `epoll_pwait` would still wait with the wrong mask, and the same kept mask serves all three. Rejected.
- **Wait on a word of its own.** No pipe's change would wake the wait, but a new wait word changes the sentry's block and the host's layout for a wake that is cheap to repeat. Rejected for now.
- **Give the mask back in the host, at every call's return.** It would cost every call a test; only these three calls set a mask, so they give it back themselves. Rejected.
