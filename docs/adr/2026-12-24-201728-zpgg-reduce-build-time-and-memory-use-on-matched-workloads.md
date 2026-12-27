# ADR chrysopoet/belljar/zpgg: Reduce build time and memory use on matched workloads

## Context

The work on “The speed and the footprint of the build” needs a clear condition for completion.

## Decision

Compare the same toolchain, inputs and outputs on the host and in the guest. Use cold release builds of the vendored Carboy tree with the same Rust version and Cargo settings on both native targets. Check all seven release libraries and run the same consumer assertions against the results separately. Compare the median elapsed time and the median of whole process tree peaks in the build groups. Keep the compact layer and guest allocator settings explicit. A new compact layer trades capacity for smaller tables and earlier spill. The guest aligns anonymous mappings of at least one MiB when possible and gives up free blocks without delay. Only a fresh replacement confirmed by the host lets a reused block skip clearing. Existing layers retain their capacity and resume with the ordinary memory policy.

## Consequences

Repeated builds produce equivalent outputs with lower median elapsed time and lower peak memory than the host baseline.
