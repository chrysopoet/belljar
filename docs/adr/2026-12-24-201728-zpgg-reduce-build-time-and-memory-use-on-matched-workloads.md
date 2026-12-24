# ADR chrysopoet/belljar/zpgg: Reduce build time and memory use on matched workloads

## Context

The work on “The speed and the footprint of the build” needs a clear condition for completion.

## Decision

Compare the same toolchain, inputs and outputs on the host and in the guest.

## Consequences

Repeated builds produce equivalent outputs with lower median elapsed time and lower peak memory than the host baseline.
