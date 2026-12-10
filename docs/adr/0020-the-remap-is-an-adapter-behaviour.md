---
number: 0020
title: "The remap is an adapter behaviour, not a port call: the Platform contract is unchanged, and a measurement seam shows the remap's effect"
type: piece
status: Approved
date: 2026-12-10
amends: []
needs: [0001, 0019]
---
# ADR 0020: The remap is an adapter behaviour, not a port call: the Platform contract is unchanged, and a measurement seam shows the remap's effect

Approved by the owner's standing instruction of 2026-12-10 to approve belljar's ADRs with the recommended options, for belljar's phase 3 (organisation ADR 0003).

## Context

[ADR 0019](0019-the-remap-after-a-boundary-call.md), decision 1, remaps the host pages a boundary write read. Its gate is a footprint within 1 MiB of its level before the host read, after the remap. The principles check of the first implementation found three gaps: no test showed that the remap does anything, the placement of the remap was not recorded, and the README did not describe it.

## Decision

1. **The remap is an adapter behaviour.** `HvfPlatform` performs it inside a boundary write, on the host thread that served the call, before the next call is answered. It is not a method of `belljar::Platform`. The sentry, the core and every other adapter are unchanged, so the contract that every `Platform` passes (ADR 0001) is unchanged. A caller of `run` sees the same outcome, with the same output, whether the remap runs or not.
2. **A measurement seam, not a production option.** `HvfPlatform::with_remap(false)` turns the remap off, and `with_footprint_probe` calls a probe with the process's footprint at `before-read`, `read` (after the copy, before the remap) and `remapped`. Both are documented as for measurements and tests; a caller that does not use them gets the remap on, as before.
3. **The test shows the effect.** `tests/remap.rs` runs a program that writes 56 MiB of its own memory in one call (`WRITE_BIG`) twice, once with the remap off as the control and once on. The control's footprint stays 58.7 MB above its level before the read; with the remap on, it returns to that level. The test fails with the remap disabled in the code, as the run showed.
4. **Measured.** ledgerbook, 5 recorded runs each: with the remap on, the host read adds 58,736,664 bytes and the footprint after the remap is 0 bytes above its level before the read (batch `20261210T132724-06f7`); with it off, the footprint stays 58,736,664 bytes above (batch `20261210T132725-1688`). The gate of ADR 0019 is met.

## Consequences

- The remap runs on every boundary write, including small ones. Measured with `WRITE_SMALL`, which makes 14,336 writes of 4 KiB, ledgerbook, 5 runs each: a run takes a median of 351 ms with the remap on (batch `20261210T132936-67c3`) and 321 ms with it off (batch `20261210T132939-d633`). That is about 2 µs a write, with overlapping spread (on: 334 to 388 ms; off: 283 to 340 ms). The ring's gates (ADR 0018) were measured before this change and are measured again in the ring's own change, with this cost in place.
- The probe and the switch are on the adapter, so a port change does not reach them. Removing them would break the test, which is the intent.
- Only macOS on Apple silicon runs the remap. On other systems `HvfPlatform` is the stub of ADR 0001.

## Alternatives considered

- **A `remap` method on the `Platform` port.** It would make every platform, the KVM and WHP ones too, carry a call that means something only for Hypervisor.framework. Rejected: the remedy is a Mach behaviour of this adapter, and the core must not know it (ADR 0001).
- **The remap always on, with no seam.** Then the effect could be shown only by a footprint reading before and after, which the test cannot separate from the guest's own charge. Rejected: the control is needed to show the charge exists.

## Open questions

None.
