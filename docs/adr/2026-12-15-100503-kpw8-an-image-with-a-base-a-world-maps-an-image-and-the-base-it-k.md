+++
id = "chrysopoet/belljar/kpw8"
area = "data"
needs = ["chrysopoet/belljar/x397", "chrysopoet/belljar/tu5k", "chrysopoet/belljar/rncn"]

[[claim]]
id = "c1"
text = "A world over an image and its base reads a changed file from the image and an unchanged large file from the base whole, runs a program the base holds, maps the large file's pages, and a second world maps the pair again unchanged; the image holds less than the large file"
check = "test crates/belljar-hvf/tests/base.rs::a_world_sees_one_tree_from_an_image_and_its_base"

[[claim]]
id = "c2"
text = "An image that keeps data in a base is image_base_mismatch when given no base or another, and an image with no base reads as it is when given one"
check = "test crates/belljar-hvf/tests/base.rs::an_image_given_no_base_or_another_is_refused"

[[claim]]
id = "c3"
text = "A world over an image and its base writes a layer, and the next world goes on from it over the same pair and reads the base's file under it"
check = "test crates/belljar-hvf/tests/base.rs::a_layer_over_an_image_and_its_base_goes_on_in_the_next_world"

[[claim]]
id = "c4"
text = "run --base reads an image over its base, and without --base the image is refused with image_base_mismatch and exit 2"
check = "test crates/belljar-cli/tests/cli.rs::a_run_over_an_image_and_its_base_with_base_and_refused_without"

[[claim]]
id = "c5"
text = "A world's start on a kept platform over an image and its base of 64 MiB is within 25 % of the median over the same tree whole, and so is the platform's first world"
check = "command ledgerbook compare --measurement belljar-base-start --batch 20261215T100709-f8d5 --observation median_ns --a whole --b over --require-not-worse over --tolerance 25 && ledgerbook compare --measurement belljar-base-start --batch 20261215T100709-f8d5 --observation first_ns --a whole --b over --require-not-worse over --tolerance 25"

[[claim]]
id = "c6"
text = "A world over an image and its base is kept where it waits, a clone given the same pair goes on from it, and a clone given the image alone is image_base_mismatch"
check = "test crates/belljar-hvf/tests/base.rs::a_clone_goes_on_over_the_snapshots_image_and_base"

[[claim]]
id = "c7"
text = "A world whose image places a root and a toolchain as shared images runs a program of each, reads the toolchain's large file whole and maps its pages, and a second world maps the same images again unchanged; the world's image holds less than the large file"
check = "test crates/belljar-hvf/tests/shared.rs::a_world_sees_one_tree_from_its_image_and_its_shared_images"

[[claim]]
id = "c8"
text = "An image whose shared images are not all given, are given out of order, are others, or that is given more than it names, is image_shared_mismatch, before anything runs"
check = "test crates/belljar-hvf/tests/shared.rs::an_image_not_given_its_shared_images_in_order_is_refused"

[[claim]]
id = "c9"
text = "A world over shared images writes a layer, a file of a shared image copied up and changed, and the next world goes on from it over the same images"
check = "test crates/belljar-hvf/tests/shared.rs::a_layer_over_shared_images_goes_on_in_the_next_world"

[[claim]]
id = "c10"
text = "run --shared, repeated in the image's order, reads an image with its shared images, and a shared image missing is image_shared_mismatch with exit 2"
check = "test crates/belljar-cli/tests/cli.rs::a_run_with_shared_images_with_shared_and_refused_without"

[[claim]]
id = "c11"
text = "A world's start on a kept platform over an image with a root of 32 MiB and a toolchain of 256 MiB as shared images is within 25 % of the median over the same tree whole, and so is the platform's first world"
check = "command ledgerbook compare --measurement belljar-shared-start --batch 20261215T120953-1b54 --observation median_ns --a whole --b shared --require-not-worse shared --tolerance 25 && ledgerbook compare --measurement belljar-shared-start --batch 20261215T120953-1b54 --observation first_ns --a whole --b shared --require-not-worse shared --tolerance 25"
+++
# An image with a base: a world maps an image and the base it keeps unchanged data in, one after the other, as one tree

## Context

- Read on 2026-12-15: a world's root is one carboy image, mapped read-only at the image's address and read in place by the sentry and the host ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)), its file pages mapped into the program ([ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md)), and its layer written over it ([ADR rncn](2026-12-10-165922-rncn-layer.md)).
- carboy refreshes an image from an earlier one and keeps the unchanged files' data in that earlier image, its base: the new image holds only what changed, and names its base by digest. A base has no base of its own, so a reader opens at most two files (carboy's ADR k7qa).
- A caller that changes a few files of a large tree, such as a project between two commands, writes a small image over the same base each time, if a world can read it. Until now a world could not, so the caller wrote the tree whole again.
- carboy also composes an image from whole images placed at paths, its shared images: a root at `/` and a toolchain at `/toolchains/<kind>`, with the caller's own files over them. Such an image keeps their files' bytes in them, names each by digest in its order, and holds only their tables (carboy's ADR k7qa, at most 16). A sandbox that roots every world in the same root and packs gives each world one small image, if a world can read it.
- The image's range of the guest is 16 GiB.

## Current State

- **A world takes the image's base with `World::base`,** and the command with `run --base PATH`. An image that names no base reads as it is, a base given or not.
- **A world takes the image's shared images with `World::shared`,** once for each in the image's order, and the command with `run --shared PATH`, repeated.
- **The host maps the files as one range,** read-only: the image from the image's address, then the base, then each shared image in order, each from the next host page after the one before. The VM maps the range once, and a later world over the same files maps nothing again.
- **The sentry and the host read the image over its base and with its shared images.** The sentry is told the image's own length and where its base lies in the range, in the control block, and where each shared image lies, in a table after the ring in its block; it opens the image with them. A file's bytes, wherever they are, lie in the range, so a read, a file mapping, a program's load, the layer's copy of a file and the host's reads of program memory work as they do on one image.
- **The files are checked once,** before the first world maps them, as one image is: the image on its base and with its shared images, each with the digest the image names. An image that names a base and is given none, or another, is `ImageBaseMismatch` (`image_base_mismatch`, exit 2); one whose shared images are not all given in its order, or are others, or that is given more than it names, is `ImageSharedMismatch` (`image_shared_mismatch`, exit 2); both before anything is mapped.
- **They together must fit the image's range,** 16 GiB, else `ImageTooLarge`.
- **A layer and a snapshot are over the same files:** a layer goes on in the next world over the same image, base and shared images, and a clone is given the snapshot's.
- **Writes stay in the selected layer.** A write to a file in the base or the overlying image is visible to a world that resumes that layer. A new layer over the same pair reads the original bytes. Neither input file is replaced or updated when a world ends.
- **The sentry is made in its place.** `Sentry` is 29 KiB, and the start's stack is 64 KiB: the sentry is written into its static slot and given its layer there (`attach_layer`), and the shared images are opened into the sentry's state, so the start holds one sentry and no shared image on its stack.
- **A start costs what it costs over the tree whole:** over a base of 64 MiB with one file changed, a world's start on a kept platform and the platform's first world, which checks and maps the files, are each within 25 % of the median over the same tree whole (measurement `belljar-base-start`); and so over a root of 32 MiB and a toolchain of 256 MiB as shared images, whose world's image holds only their tables (measurement `belljar-shared-start`).

## Consequences

**Positive**

- A caller that refreshes a tree writes only what changed, and a world reads it over the earlier image, on disk once for every image over it.
- A caller that roots every world in the same root and toolchains writes each world's image with their tables alone, and the root and toolchains are on disk once for every world.
- Nothing in the sentry's file calls changed: the base is more of the same range.

**Negative**

- The base's pages are in the image's range of every world over it, as the tree whole would be.
- A shared image is whole: it has no base and no shared images of its own, as carboy holds it. A root or a toolchain refreshed in place is a new shared image, and each world's image over it is written again.
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **The image and its base as two ranges of the guest,** each at its own address. A file's bytes would be in either, and every call that turns an image's bytes into a guest address would ask which. Rejected for one range.
- **A whole image written from the pair by the caller.** It reads and writes the tree whole at each change, which a base is meant to save. Rejected.
- **Several images mapped side by side as roots of their own,** each at its path in the guest's tree, with a layer over them all. The sentry would join the trees at each lookup, and a path would be read in one of several images. Rejected for carboy's shared images, where one image's tables name every path and a file's bytes lie in one of the mapped files.
- **The base found by its digest** in a folder of images. A world would search the machine for files; the caller already holds both. Rejected for the path given.
