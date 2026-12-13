+++
id = "798r"
title = "A file the layer has not written"
date = 2026-12-11
needs = ["tu5k", "gnmn", "x5cd"]
amends = ["tu5k"]
supersedes = []

[[claims]]
id = "c1"
text = "After the layer has changed, a read-only mapping of a file the layer has not written is at the image's address, for a descriptor opened before the change and for one opened after"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claims]]
id = "c2"
text = "Once the layer holds a write to a file, a mapping of that file is a copy that shows the write"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change"

[[claims]]
id = "c3"
text = "A mapping of a file the layer holds bytes of is a copy that shows those bytes"
check = "test crates/belljar-linux/tests/layer.rs::a_mapping_after_a_change_is_a_copy_through_the_layer"
+++
# ADR 798r: A file the layer has not written

## Context

[ADR af7k](../8-process/af7k-what-phase-3-still-needs-after-the-zeroing-fix.md) put two things first: measure the build gate again, because [ADR gnmn](../3-interfaces/gnmn-more-open-files-256-descriptors-and-descriptions.md)'s figure was stale, and then make it faster where that measurement points.

**The gate, measured again on main** (ledgerbook `belljar-step-6d-gate`, batch `20261211T084049-4aa0`, 10 runs a cell after a warm-up, interleaved, step-6b's scripts unchanged; all 60 runs passed). Medians:

| Project | Host | World | World over host |
|---|---|---|---|
| fsworkload | 622 ms | 701 ms | +12.6 % |
| prmerge | 739 ms | 806 ms | +9.1 % |
| carboy | 1434 ms | 1961 ms | +36.7 % |

carboy's world also holds 1814 MiB at its peak (tree footprint), against 323 MiB on the host.

**Part of the gap was the gate's script, not belljar.** Step-6b's world script runs belljar through `.cargo/sign-and-run.sh`, which signs the binary again before every run. macOS checks a new signature on the first start after it, and that check took about 70 ms of each world run (a world running `true`: 90 to 100 ms on the first start after signing, 20 to 30 ms on the next, three times each, 2026-12-11). An installed belljar is signed once. So most of the small projects' gap was the measurement.

**Most of the rest is copies.** A temporary profile of the sentry counted it (`profile.patch` in step-6d, counters kept under the lock and read by the host at the end; ledgerbook `belljar-step-6d-profile`, batch `20261211T090551-7ca3`, 5 cold builds of carboy each way; medians). Once the layer holds any change, every mapping of a file is a copy read through the layer, because `file_mmap` maps from the image only while the layer has no change at all ([ADR tu5k](tu5k-step-5a-mmap-of-an-image-file.md), decision 1). A build writes its output folder in its first milliseconds. From then on, each compiler copies its own 110 MB driver library and every other library it maps, all files that nothing writes. On main: 1,165 copies of files, 11.4 GB in all, made under the sentry's lock. The lock was held for 0.95 s of a 1.96 s run (22.8 M ticks of the 24 MHz counter), vCPUs waiting for it spun for 3.7 s of CPU, and the pool's peak was 1,244 blocks of 2 MiB.

The sentry could not tell a file the layer had not written from one it had. carboy's ADR 0015 adds that answer: `LayerView::find_image_bytes`.

## Decision

1. **A file the layer has not written is mapped as an image file, whatever else the layer holds.** This amends ADR tu5k, decision 1, whose first condition was that the world is sealed or its layer has had no change. When the layer has changes, `file_mmap` asks carboy's `LayerView::find_image_bytes` for the descriptor's path. If the answer is the image's bytes, the mapping is decided as for a sealed world: the image's address when ADR tu5k's other conditions hold, otherwise a copy from the image's bytes. A file the layer holds bytes of is still a copy through the layer, as before.
2. **The answer is asked at each mapping, not kept on the descriptor.** A descriptor opened before a change and one opened after both get it, and a write to the file between two mappings is seen by the next. The question costs one lookup in the layer's index, the same as the read of the file's size that a copy already made.
3. **The gate is measured with belljar signed once.** Step-6d's scripts build each belljar and sign it in the spec's setup, not before every run, so the world column measures belljar and not macOS's check of a new signature. Step-6b's scripts stay as they were, because ADR gnmn's results were recorded with them.
4. **`execve` is left as it is.** It reads a program through the layer once the layer has changes. That costs lookups, not copies of mapped libraries, and the profile did not show it.

### Results

All with ledgerbook, from `measurements/belljar/step-6d` in the organisation's repository.

**The gate, before and after, both signed once** (ledgerbook `belljar-step-6d-mmap`, batch `20261211T085804-aa72`, 10 runs a cell after a warm-up, interleaved; all 90 runs passed). Medians, with the range:

| Project | Host | World, main | World, this change | This change against the host |
|---|---|---|---|---|
| fsworkload | 648 ms (632 to 714) | 639 ms (620 to 742) | 612 ms (591 to 691) | within the noise |
| prmerge | 767 ms (755 to 777) | 731 ms (716 to 746) | 702 ms (683 to 734) | faster; the spreads do not overlap |
| carboy | 1465 ms (1401 to 1585) | 1938 ms (1876 to 2065) | 1699 ms (1674 to 1824) | +16 %; slower, the spreads do not overlap |

- **carboy's build is 12 % faster** than main (`compare`: the spreads do not overlap). The two small projects' gains are within the noise.
- **Tree footprint, carboy:** 1831 MiB on main, 1697 MiB after (median), 321 MiB on the host. The copies were a part of it. Most of the rest is the pool's 2 MiB blocks and the copies that remain, which the next step addresses.
- **What the profile counted after** (same measurement, medians): 841 copies, 8.4 GB. 167 of them, 90 MB, are of files the layer wrote. 674 are from the image's bytes, and 588 of those are segments that a dynamic loader places with `MAP_FIXED` at a distance from the file's offset that the image's single mapping cannot show (`librustc_driver`'s text is 64 KiB further from its first segment in memory than in the file). 328 mappings were the image's address. The lock was held for 0.75 s, waits spun for 2.75 s, and the pool's peak was 1,068 blocks.
- **The speed part of the phase 3 gate (a `cargo build` within 25 % of the host) is now met** on all three projects: +16 % at worst. The rest of the gate, a toolchain and userland from packs, is not met (ADR af7k, item 3).

**Tests.** `a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change` (`belljar-linux/tests/layer.rs`): after a write to another file, a read-only mapping of a large image file is at the image's address, for a descriptor opened before the change and one opened after. Once the file itself is written, a mapping is a copy that shows the write. It fails on main.

### Not verified

- Linux and Windows behaviour of the sentry: crosscheck builds and lints for both and runs the tests on Linux and under Wine, which do not run a world. Windows behaviour is not verified.
- The profile counts with a temporary patch, which adds its own cost under the lock; its counts are exact, its times are a guide. The build times above are from the unpatched builds.

## Consequences

- A build's compilers map their libraries from the image, as a sealed world's do. That holds while the layer has not written those libraries, which is every build that does not rewrite its own toolchain.
- The world is now faster than the host on the two small projects, and 16 % slower on carboy.
- The gate's world column no longer includes macOS's check of a new signature. ADR gnmn's figures (step-6b) include it and stay as recorded.

## Alternatives considered

- **Keep the answer on the descriptor, worked out at open.** That saves the lookup per mapping, but a write after the open would have to clear it on every descriptor of the file. The lookup per mapping costs no more than the size read a copy already did. Rejected.
- **Copy once and share the copy between processes.** That needs a cache and a rule for when it goes stale, for bytes the image already holds. Rejected.
- **Map every page of a library from the image, including the segments a loader places at addresses that the image's single mapping cannot show.** That is the copy that remains: a loader maps each segment at its own address, at a distance from the file's offset that differs between segments. It needs page tables of 4 KiB pages for file mappings, which is a change of the memory's shape, and is its own ADR.
