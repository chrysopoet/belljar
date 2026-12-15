# ADR kpw8: An image with a base: a world maps an image and the base it keeps unchanged data in, one after the other, as one tree

## Context

- Read on 2026-12-15: a world's root is one carboy image, mapped read-only at the image's address and read in place by the sentry and the host ([ADR x397](2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md)), its file pages mapped into the program ([ADR tu5k](2026-12-10-174524-tu5k-image-file-mappings.md)), and its layer written over it ([ADR rncn](2026-12-10-165922-rncn-layer.md)).
- carboy refreshes an image from an earlier one and keeps the unchanged files' data in that earlier image, its base: the new image holds only what changed, and names its base by digest. A base has no base of its own, so a reader opens at most two files (carboy's ADR k7qa).
- A caller that changes a few files of a large tree, such as a project between two commands, writes a small image over the same base each time, if a world can read it. Until now a world could not, so the caller wrote the tree whole again.
- The image's range of the guest is 16 GiB.

## Decision

- **A world takes the image's base with `World::base`,** and the command with `run --base PATH`. An image that names no base reads as it is, a base given or not.
- **The host maps both files as one range,** read-only: the image from the image's address, then the base from the next host page after it. The VM maps the range once, and a later world over the same pair maps nothing again.
- **The sentry and the host read the image over its base.** The sentry is told the image's own length and where its base lies in the range, and opens the image on the base. A file's bytes, wherever they are, lie in the range, so a read, a file mapping, a program's load, the layer's copy of a file and the host's reads of program memory work as they do on one image.
- **The pair is checked once,** before the first world maps it, as one image is: the image on its base, with the base's digest the one the image names. An image that names a base and is given none, or another, is `ImageBaseMismatch` (`image_base_mismatch`, exit 2), before anything is mapped.
- **The two together must fit the image's range,** 16 GiB, else `ImageTooLarge`.
- **A layer and a snapshot are over the pair:** a layer goes on in the next world over the same image and base, and a clone is given the snapshot's image and base.
- **A start costs what it costs over the tree whole:** over a base of 64 MiB with one file changed, a world's start on a kept platform and the platform's first world, which checks and maps the files, are each within 25 % of the median over the same tree whole (measurement `belljar-base-start`).

## Consequences

**Positive**

- A caller that refreshes a tree writes only what changed, and a world reads it over the earlier image, on disk once for every image over it.
- Nothing in the sentry's file calls changed: the base is more of the same range.

**Negative**

- The base's pages are in the image's range of every world over it, as the tree whole would be.
- Several images in one world, each with its own base, are not given: one image and its base (belljar's item `several-images`).
- Not verified: Linux and Windows hosts, which have no platform.

## Alternatives considered

- **The image and its base as two ranges of the guest,** each at its own address. A file's bytes would be in either, and every call that turns an image's bytes into a guest address would ask which. Rejected for one range.
- **A whole image written from the pair by the caller.** It reads and writes the tree whole at each change, which a base is meant to save. Rejected.
- **The base found by its digest** in a folder of images. A world would search the machine for files; the caller already holds both. Rejected for the path given.
