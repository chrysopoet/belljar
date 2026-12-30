# belljar-erofs

The EROFS sidecar of a `belljar-image` snapshot: the EROFS metadata a Linux kernel mounts, written from the image, with the image as the sidecar's extra device. It is a library with no command, and its only output is the sidecar it writes. Consolidated into belljar in [ADR hfk2](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md) (formerly `carboy-erofs`).

It depends on `belljar-image` alone. It is not `belljar-layer`: it does not map or name files, and the caller gives the output path.

| Item | Does |
|---|---|
| `sidecar(image)` | Makes the sidecar of an image in memory: `Sidecar { bytes, stats }` |
| `write_sidecar(image, out)` | Writes the sidecar to `out`, whole or not at all (beside it under `.partial`, synced, renamed), and returns its `Stats` |
| `Stats` | The sidecar's length, inodes, and what its bytes are: metadata, inline tails, copied blocks, referenced bytes |
| `Error` | `NeedsBase` (the image keeps data in a base), `NeedsShared` (it takes files from a shared image), `Image` (not an image, or damaged), `TooLarge`, `Write` (the path and the system's error) |

- **Use:** a caller that wants a kernel to mount an image makes the sidecar beside it and mounts both: `mount -t erofs -o device=IMAGE SIDECAR DIR`. The sidecar holds no path to the image.
- **Files of 16 KiB or more** point at the image's data; **smaller files** are copied into the metadata. The image is unchanged.
- **Not yet:** an image whose data is in a base (a refreshed image), or in a shared image, is refused, until a second extra device is decided.
- **Layout:** the EROFS format of the Linux kernel: a superblock at byte 1024 with one extra device in slot 9, 32-byte compact inodes, 12-byte directory entries, 4 KiB blocks. The code is in `src/layout.rs`.

## Tests

- `tests/write.rs`: the layout's rules and the write's, on images made in memory and in temporary folders. They run in every group.
- `tests/mount.rs`: the kernel's side, in a Linux container: `fsck.erofs` accepts the sidecar, and the kernel mounts it and the tree read through the mount has the image's root digest. These are ignored by default. They need Docker Desktop running, and run with

  ```sh
  cargo test -p belljar-erofs --test mount -- --ignored
  ```

  They are in the local 5 min group: about ten seconds on a Mac with the image built. The container image is `tests/container/Dockerfile`, pinned to Alpine 3.23.8, erofs-utils 1.8.10 and losetup 2.41.6, built on first use. The container runs privileged, to mount.
- Not verified: the kernel of the Docker Desktop VM is the only one that mounts a sidecar here; Linux and Windows hosts are not checked beyond that container; a guest VM's kernel and block device are not.

## Measurements

The spike's program, `carboy-fs`'s example `erofs`, times the writer on the three trees; its ledgerbook specs are beside it. The figures are the evidence of ADR cswv.
