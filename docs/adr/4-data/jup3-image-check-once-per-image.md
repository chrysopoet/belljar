+++
id = "jup3"
title = "The image check once per image"
date = 2026-12-10
needs = ["zyq4", "55nn", "2qux"]
amends = []
supersedes = []

[[claims]]
id = "c1"
text = "A world on an image the platform has already checked runs with the same output"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_second_world_on_the_same_platform_runs_clean"

[[claims]]
id = "c2"
text = "Damage made in place over a checked image is refused on the next world"
check = "test crates/belljar-hvf/tests/hypervisor.rs::an_image_damaged_in_place_after_a_passing_world_is_checked_again"

[[claims]]
id = "c3"
text = "Damage put over a checked image by rename is refused on the next world"
check = "test crates/belljar-hvf/tests/hypervisor.rs::a_damaged_image_renamed_over_a_passing_one_is_checked_again"
+++
# ADR jup3: The image check once per image

## Context

Decision 1 of [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md) sets the target: a world is a reset of a kept VM, about 1.2 µs, against 72 µs for a new VM. Measured on the kept platform after step 4b-1 (ledgerbook, release build, the smallest program, a 22 MB image, 101 worlds):

- A world's start, median **3.57 ms** (batch `20261210T105334-aca9`, n = 5; the first world 7.4 ms).
- Of that, `MappedImage::open`, the image check, a median of **3.43 ms** (batch `20261210T105337-457d`, n = 5). The check runs on every world, and it is carboy's full verification of the image.

So the check, not the VM, is most of the cost. The check's result depends only on the image's bytes, which do not change while the file is unchanged.

## Decision

1. **A platform checks each image once, and a world maps a checked image without checking it again.** `HvfPlatform` keeps the identities of the images it has checked. A world whose image matches one of them is mapped as before, with no check. (Recommended over a process-wide cache, which would share state between platforms, and over no cache, which keeps the 3.43 ms.)

2. **An image's identity is its device, inode, size, modification time and change time, at nanosecond precision.** The change time is set by the kernel on every write and every metadata change, so an in-place damage cannot keep an identity. Images are renamed into place (carboy), so a new image has a new inode. A header digest was considered and rejected: it reads the file again, and the change time already covers every way the bytes can change.

3. **The check and the mapping must be the same file.** The check reads the path; the mapping uses the open file. After the check, the path's identity must equal the open file's. If the path was replaced in between, the world is refused with `ImageDamaged`, with the reason "the image was replaced while it was being checked", and nothing is cached for it.

4. **The cache is bounded.** It holds at most 16 identities; when full, it starts again from none. A platform's memory therefore does not grow with the number of images it sees.

5. **The content gap stays as ADR sym3 records it.** carboy's check covers structure, not the content digests. A cached image inherits that gap; it does not widen it. Closing the gap is carboy's, and is not needed for this step.

6. **The start's measurement is a spec, and its program is an example of the crate.** `examples/start.rs` runs the smallest program on one kept platform and prints one JSON line; `examples/start_parts.rs` times the image check alone. The ledgerbook specs in `measurements/belljar/step-4b2/` call them, so they stay as the measurement programs, documented here, and are not product code.

### Tests

- `a_damaged_image_renamed_over_a_passing_one_is_checked_again` and `an_image_damaged_in_place_after_a_passing_world_is_checked_again` (`tests/hypervisor.rs`): after a world ran on an image, damage put over it by rename, or in place, is refused on the next world. Both would fail if the identity ignored the change of the file.
- `a_second_world_on_the_same_platform_runs_clean` covers a cache hit; the existing damage tests cover a first check.

### Measurements

Release build, the same spec, Apple M5 Pro, macOS 27.2:

| Measure | Before | After | Batch |
|---|---|---|---|
| A world's start, median | 3.57 ms (n = 5) | **0.169 ms** (n = 5, range 0.163 to 0.196 ms) | `20261210T105334-aca9` → `20261210T105500-8dd7` |
| The first world of a process | 7.4 ms median | 7.4 ms median (the first world still checks) | same |
| The image check alone | 3.43 ms | not run on a cached world | `20261210T105337-457d` |

The start is 21 times faster. The start is still about 140 times the 1.2 µs target. What remains is mapping and unmapping the 64 MiB region and the image, and loading the program, per world. That is the floor of the current region handling, and it is the work of decision 2 of [ADR zyq4](../6-quality/zyq4-speed-memory-and-image-reads-after-spike-1.md) (a kept region), in the next step, 4b-2b.

**The 1.2 µs gate is not met by this step.** The gate stands; the next ADR states the measured floor of the reset once the region is kept.

## Consequences

**Positive**
- Every world after the first on an image starts without the check: 0.17 ms against 3.6 ms.
- A damaged image is still refused, both when it is first seen and when it is changed later.

**Negative**
- A cache entry holds for the life of its platform. An image changed in a way that keeps its change time (a clock set back by hand, an unusual filesystem) is not checked again. The identity is the kernel's, and the risk is the same as for any file cache.
- The first world on each image still costs the check: 7.4 ms.

## Alternatives considered

- **A process-wide cache.** Shared across platforms, so one platform's checks would apply to another's. Rejected: the cache belongs to the platform that holds the VM.
- **A header digest in the identity.** It reads the file on every world, which is the cost being removed. Rejected.
- **Checking in a background thread.** The first world would still wait, and the work is the same. Rejected.
- **No check, trusting the path.** A damaged image would reach the sentry. Rejected: the check is what refuses it.
