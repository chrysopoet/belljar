# belljar footprint

Answers the open question of [belljar ADR zyq4](../../../docs/adr/2026-12-09-180331-zyq4-speed-ring-host-touched-memory-and-gates.md): how much of Hypervisor.framework a process holds once shared pages are left out.

- `probe.c` prints its own `phys_footprint` and resident size (`task_info`, `TASK_VM_INFO`) as one JSON line. Built plain, linked, and with `-DHVF_CALL` (creates a VM and reports while it is alive).
- `footprint-spec.toml` runs the three cells (`plain`, `linked`, `created`) with ledgerbook, 20 runs each, interleaved. Run from belljar's checkout: `ledgerbook spec run $CHRYSOPOET/measurements/belljar/footprint/footprint-spec.toml`.

The batch `20261209T152319-9590` in the same measurement holds 20 runs of the `created` cell that failed: the probe printed twice in that mode. Its output was fixed and the cell rerun in batch `20261209T152327-f40c`, which the ADR cites.
