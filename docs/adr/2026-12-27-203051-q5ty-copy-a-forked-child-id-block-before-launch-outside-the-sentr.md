+++
id = "chrysopoet/belljar/q5ty"
area = "design"
needs = ["chrysopoet/belljar/as6z"]

[[claim]]
id = "c1"
text = "Concurrent forks see the right private child ID before exec and leave the parent ID word untouched."
check = "test crates/belljar-hvf/tests/fork.rs::threads_fork_and_exec_at_once_and_each_child_gets_its_own_arguments"

[[claim]]
id = "c2"
text = "A child leaving a thread running does not affect a later space."
check = "test crates/belljar-hvf/tests/fork.rs::a_process_that_ends_with_a_thread_running_leaves_no_trace_in_the_memory_others_get"

[[claim]]
id = "c3"
text = "Diagnostic counters have unique names and fit the result block."
check = "test crates/belljar-linux/src/counts.rs::the_names_are_unique_and_fit_the_result_block"
+++
# Copy a forked child ID block before launch outside the sentry lock

## Context

The child ID write may copy a whole shared 2 MiB block. The child has no
running thread yet, so the copy can finish before the host starts it.
An ordinary read into live memory or pipe transfer has no such boundary.

## Current State

For a fork with only the child ID write, reserve a private block and pin
the shared source under the lock when the four bytes lie in one shared
block. Copy outside the lock after marking the child as starting. Release
the pin before taking the lock again because freeing a block waits for pins.
Check the child, address space and original entry again, install the copy
in the child, write its ID and restore the parent space before launch.
On a failed stack allocation discard both the pin and the reservation.
Other memory adapters and calls with a parent ID write stay synchronous.

## Consequences

On Apple silicon, five instrumented Carboy builds in Ledgerbook batch
`20261227T202403-44f5` attributed 61.8 to 70.7 percent of sampled
acquisitions to system call dispatch. In `20261227T202535-0077` the median
build copied 21882 file pages. Translation replacement took 193686 ticks,
data copy 91347 and cache synchronization 80186. The translation phase
includes barriers and invalidation. These readings cannot isolate the
cost of a single instruction or explain a historical change by themselves.

In `20261227T202938-0e97` all 20 interleaved builds passed. The median
number of synchronous clone copies fell from 24 to zero, lock wait ticks
from 3085736.5 to 2900522 (p = 0.015). Hold time (p = 0.579) and wall time
(1607.922 to 1614.512 ms, p = 0.165) had overlapping ranges. This supports
the narrow split on this workload. Keep pipe copies, general mutable buffers
and partial zeroes under their existing rules until their lifetimes are proved.
See the [profile procedure](../../crates/belljar-hvf/measurements/worlds/README.md).
