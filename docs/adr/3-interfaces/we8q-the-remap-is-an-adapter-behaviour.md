+++
id = "we8q"
title = "The remap is an adapter behaviour"
date = 2026-12-10
needs = ["4bc4", "3ybz"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A touched range is rounded out to whole host pages and kept inside the region"
check = "test crates/belljar-hvf/src/mac.rs::a_range_is_rounded_out_to_host_pages_and_kept_in_the_region"

[[claims]]
id = "c2"
text = "An empty range remaps nothing"
check = "test crates/belljar-hvf/src/mac.rs::an_empty_range_remaps_nothing"
+++
# ADR we8q: The remap is an adapter behaviour

## Context

[ADR 3ybz](3ybz-the-ring-for-host-crossings.md), decision 1, remaps the host pages a boundary write read. Its gate is a footprint within 1 MiB of its level before the host read, after the remap. The principles check of the first implementation found three gaps: no test showed that the remap does anything, the placement of the remap was not recorded, and the README did not describe it.

## Decision

1. **The remap is an adapter behaviour.** `HvfPlatform` performs it inside a boundary write, on the host thread that served the call, before the next call is answered. It is not a method of `belljar::Platform`. The sentry, the core and every other adapter are unchanged, so the contract that every `Platform` passes (ADR 4bc4) is unchanged. A caller of `run` sees the same outcome, with the same output, whether the remap runs or not.
2. **A measurement seam, not a production option.** `HvfPlatform::with_remap(false)` turns the remap off, and `with_footprint_probe` calls a probe with the process's footprint at `before-read`, `read` (after the copy, before the remap) and `remapped`. Both are documented as for measurements and tests; a caller that does not use them gets the remap on, as before.
3. **The test shows the effect.** `tests/remap.rs` runs a program that writes 56 MiB of its own memory in one call (`WRITE_BIG`) twice, once with the remap off as the control and once on. The control's footprint stays 58.7 MB above its level before the read; with the remap on, it returns to that level. The test fails with the remap disabled in the code, as the run showed.
4. **Measured.** ledgerbook, 5 recorded runs each: with the remap on, the host read adds 58,736,664 bytes and the footprint after the remap is 0 bytes above its level before the read (batch `20261210T132724-06f7`); with it off, the footprint stays 58,736,664 bytes above (batch `20261210T132725-1688`). The gate of ADR 3ybz is met.

## Consequences

- The remap runs on every boundary write, including small ones. Measured with `WRITE_SMALL`, which makes 14,336 writes of 4 KiB, ledgerbook, 5 runs each: a run takes a median of 351 ms with the remap on (batch `20261210T132936-67c3`) and 321 ms with it off (batch `20261210T132939-d633`). That is about 2 µs a write, with overlapping spread (on: 334 to 388 ms; off: 283 to 340 ms). The ring's gates (ADR 3ybz) were measured before this change and are measured again in the ring's own change, with this cost in place.
- The probe and the switch are on the adapter, so a port change does not reach them. Removing them would break the test, which is the intent.
- Only macOS on Apple silicon runs the remap. On other systems `HvfPlatform` is the stub of ADR 4bc4.

## Alternatives considered

- **A `remap` method on the `Platform` port.** It would make every platform, the KVM and WHP ones too, carry a call that means something only for Hypervisor.framework. Rejected: the remedy is a Mach behaviour of this adapter, and the core must not know it (ADR 4bc4).
- **The remap always on, with no seam.** Then the effect could be shown only by a footprint reading before and after, which the test cannot separate from the guest's own charge. Rejected: the control is needed to show the charge exists.
