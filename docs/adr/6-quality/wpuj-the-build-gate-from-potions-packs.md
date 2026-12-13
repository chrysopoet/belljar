+++
id = "wpuj"
title = "The build gate from potion's packs: met"
date = 2026-12-11
needs = ["gnmn", "x5cd", "798r", "cakk"]
amends = []
supersedes = []
+++
# ADR wpuj: The build gate from potion's packs: met

## Context

The gate of step 3 of the sandbox design is a `cargo build` in belljar within 25 % of the host, **with its toolchain and userland from packs**. [ADR 798r](../4-data/798r-a-file-the-layer-has-not-written-is-mapped-from-the-image.md) brought carboy's cold build to 1699 ms against the host's 1465 ms, but on a root copied from a Linux container, a stand-in for packs ([ADR gnmn](../3-interfaces/gnmn-more-open-files-256-descriptors-and-descriptions.md)), because potion's userland held no linker. [ADR af7k](../8-process/af7k-what-phase-3-still-needs-after-the-zeroing-fix.md), item 3, and [ADR y7fh](../8-process/y7fh-what-is-still-needed-after-the-cancel-and-the-schema-check.md), item 4, list the packs as what is left.

On 2026-12-11 potion's userland gained `gcc`, `binutils` and the C library's headers (potion's ADR 0009, set `2026.12.11`, digest `dfe1e28c…71b4`), and potion's Rust pack is `1.100.1`, digest `b1bc621b…27d7` (potion's ADR 0003). Together with the gate's three projects they make an image of 1.22 GB, which [ADR cakk](../2-design/cakk-an-image-of-up-to-16-gib-mapped-at-4-gib.md) lets a world map.

**Order.** As in [ADR cakk](../2-design/cakk-an-image-of-up-to-16-gib-mapped-at-4-gib.md), the code was written before the ADR (general documentation rules). Found by `principles-check` on 2026-12-11, as in [ADR cakk](../2-design/cakk-an-image-of-up-to-16-gib-mapped-at-4-gib.md).

## Decision

1. **The gate's root is composed from the packs, by the caller, into one image.** The userland pack is the root, the Rust pack's `cargo/` and `rustup/` go under `/usr/local`, and the projects under `/work`. Each pack is checked against its digest by keeping it in potion's store first, and the folder is packed by carboy. The script is the organisation's `measurements/belljar/step-6g/make-root.sh`. belljar gains no code for it: a world runs one image, and composing packs is its caller's work, as ampoule's zones will be.
2. **The gate is measured as before:** a cold `cargo build --release --offline` of three projects on the host and in a world with a layer, interleaved, 10 runs each; and 100 cold builds of carboy in a row, each of which must end 0 ([ADR x5cd](../4-data/x5cd-a-block-used-before-is-zeroed-before-its-entry-names-it.md)'s criterion).
3. **The same world checks potion's step-4 criterion:** `sh -c`, `ls` and `git status` from the userland pack, with no guest image.

### Results

Measured with ledgerbook on 2026-12-11, belljar release at the branch of ADR cakk, on the 1.22 GB image (digest checked by each spec):

| Measure | Host | World from packs | Batch |
|---|---|---|---|
| carboy, cold release build (median, range, n=10) | 1436 ms (1408 to 1467) | 1672 ms (1622 to 1714), **+16.4 %** | `belljar-step-6g-gate`, `20261211T120400-978f` |
| fsworkload | 644 ms (621 to 692) | 578 ms (565 to 669), 10 % less | same |
| prmerge | 755 ms (746 to 803) | 669 ms (661 to 695), 11 % less | same |
| carboy, peak footprint of the process tree | 330 MiB | 1713 MiB | same |
| 100 cold builds of carboy in a row | | 100 of 100 end 0 | `belljar-step-6g-reliability`, `20261211T120521-c0f7` |
| `sh -c`, `ls`, `git status --branch` and `git log` from the userland pack | | 10 of 10 give the expected answer | `belljar-step-6g-criterion`, `20261211T120811-f25a` |

**The gate is met:** carboy's build in a world whose toolchain and userland are potion's packs is 16.4 % over the host's, inside the 25 % bar, with the spreads apart, and reliable. The two small projects are faster in the world than on the host. The packs' toolchain is not the stand-in's (gcc 16.2.0 and binutils 2.47 against Debian's gcc 14), and carboy's build took 1672 ms here against the stand-in's 1699 ms in ADR 798r's sitting: not compared in one sitting, so no claim is made of it.

## Consequences

- Step 3 of the sandbox design has its gate met on macOS: the world builds with no guest image, no Docker image, and its toolchain and userland from packs kept by digest.
- **The footprint is not part of the gate and is still about 5 times the host's** (1713 MiB against 330 MiB). [ADR k2q7](../4-data/k2q7-a-file-mapping-names-the-images-pages-in-4-kib-tables.md) is the plan for it, and for a build faster than the host's.
- **Each pack is copied into the root.** A world that maps packs where they are kept, with no copy, needs several images in one world, and a layer over them: a question for carboy first (the deferred ADR).
- **The userland was installed by a one-off install world** (Docker, writing to a case-sensitive volume), because ampoule's VM install world keeps its copy of a folder on macOS's main volume, which ignores case (potion's ADR 0009).
- **Not verified:** Linux and Windows behaviour; the packs for `x86_64`.

## Alternatives considered

- **Keep the root copied from a Linux container.** It met the speed part, but not "from packs". Rejected: the gate names packs.
- **Several images in a world, one for each pack.** No copy, and the right shape later, but it needs a layer over several images in carboy first. Kept for the deferred ADR.
