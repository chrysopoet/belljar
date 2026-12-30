+++
id = "chrysopoet/belljar/zpgg"
area = "quality"

[[claim]]
id = "c1"
text = "Repeated builds produce equivalent outputs with lower median elapsed time and lower peak memory than the host baseline."
check = "command bash crates/belljar-hvf/measurements/worlds/check-charge.sh 20261227T224908-5609 replace && ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" summary --measurement belljar-compact-build --batch 20261227T035123-9ca2 --require-completed && ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" compare --measurement belljar-compact-build --batch 20261227T035123-9ca2 --observation wall_time --a host-build --b compact-build --require-better compact-build && ledgerbook --db \"$HOME/.chrysopoet/workspaces/chrysopoet/ledgerbook/ledgerbook.db\" compare --measurement belljar-compact-build --batch 20261227T035123-9ca2 --observation tree_peak_footprint --a host-build --b compact-build --require-better compact-build"
+++
# Reduce build time and memory use on matched workloads

## Context

The work on “The speed and the footprint of the build” needs a clear condition for completion.

## Current State

Compare the same toolchain, inputs and outputs on the host and in the guest. Use cold release builds of the vendored Carboy tree with the same Rust version and Cargo settings on both native targets. Check all seven release libraries and run the same consumer assertions against the results separately. Compare the median elapsed time and the median of whole process tree peaks in the build groups. Keep the compact layer and guest allocator settings explicit. A new compact layer trades capacity for smaller tables and earlier spill. The guest aligns anonymous mappings of at least one MiB when possible and gives up free blocks without delay. Only a fresh replacement confirmed by the host lets a reused block skip clearing. Existing layers retain their capacity and resume with the ordinary memory policy.

Qualify the memory policy before comparing peaks. Require full and sparse rewrites to count the live pages within the tolerance in the [host control](../../crates/belljar-hvf/measurements/worlds/README.md#charges-after-a-block-is-released). Match the policy to the tested build. The compact comparison uses fresh replacement. A release-only build fails this control on the measured host and cannot claim lower memory from its reported peak. Repeat the control when changing the policy or host.

## Consequences

Repeated builds produce equivalent outputs with lower median elapsed time and lower peak memory than the host baseline.
