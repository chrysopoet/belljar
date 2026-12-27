# ADR chrysopoet/belljar/mujc: Prepare clean mappings between repeated clones of a stable snapshot

## Context

On 2026-12-27 a 64 MiB world missed the one millisecond goal after 20 ms idle.
In Ledgerbook batch `20261227T163921-5516` the median full call took 2114 µs.
With timing probes, mapping took 1301 µs and register and input restoration
took 16 µs. The mapping interval includes the first control word read.
These probes do not count page faults or distinguish their cost from VM calls.

## Decision

Use `HvfPlatform::with_prepared_clones()` when a caller expects repeated
read-only clones of one immutable snapshot. The caller must keep the file
immutable while the platform lives. After a successful clone the clearing
thread discards all private writes, clears the other dirty blocks and maps
fresh private ranges from the same open file. It marks the region ready
only after the last mapping succeeds.

The next caller still checks the image, snapshot, processor and clock.
It joins the clear before touching the region. Only a matching verified
file identity can take the prepared mappings. A different snapshot, a
writable clone or a fresh world first returns them to anonymous memory.
An error during preparation follows the existing clear failure path.
Ordinary platforms continue to clear without preparing the next clone.

## Consequences

Ledgerbook batch `20261227T164409-f8ae` at `67f4365` completed all 80 runs.
Each group has ten interleaved runs after one warm-up. Each run takes the
median of 101 complete calls after a priming clone. On this Apple Silicon Mac
the median after 20 ms idle fell from 2157 to 826 µs without probes. At 1 ms
it fell from 359 to 188 µs. With probes the mapping interval at 20 ms fell
from 1317 to 12 µs. These are separate medians.

Run [the spec](../../crates/belljar-hvf/measurements/worlds/clone-idle.toml) from the product root.
The timing excludes the first clone, the gap and the final background clear.
Preparation can cost work for an unused clone and retain a mapping until a
different world or platform shutdown. No energy saving is established.

## Alternatives

Keeping the last running clone's mappings would retain private writes.
Preparing every platform would charge callers that never reuse a snapshot.
Changing thread priority would affect unrelated work and leave the mapping
cost on the next caller's path.
