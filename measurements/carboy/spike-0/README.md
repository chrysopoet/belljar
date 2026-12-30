# carboy spike 0

The program and specs of [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). It is thrown away when carboy's step 1 decides the real image format. It is not a crate of carboy.

## The program

`spike-0 --help` prints its usage.

| Command | Does |
|---|---|
| `spike-0 pack TREE IMAGE` | Packs the folder into a throwaway image (`CBY0` version 1): header, entries sorted by path component, names, then the file data from a 4 KiB boundary. Prints the entries, size, time and checksum |
| `spike-0 read --host TREE --check IMAGE` | Lists every directory and opens, reads to the end and closes every file with the host's calls. Fails with exit code 3 if the checksum is not the one packed in `IMAGE` |
| `spike-0 read --image IMAGE [--no-read-set]` | The same calls answered from the mapped image, as a sentry would: binary search in the index, a file-descriptor table, the read-set bit, a copy |

Each prints one JSON object, timed inside the program. It depends on `memmap2` only.

## The specs

| Spec | Cells | Runs |
|---|---|---|
| `warm-spec.toml` | `host-warm`, `image-warm`, `image-warm-no-read-set` on `ws-100000` | 10 each, one warm-up, interleaved |
| `cold-spec.toml` | `host-cold`, `image-cold`; `sudo -n /usr/sbin/purge` before each run | 5 each |
| `scale-spec.toml` | `image-warm-1m` on `ws-1000000` | 5, one warm-up |
| `pack-spec.toml` | Packing `ws-100000` (measurement `carboy-spike-0-pack`) | 5, one warm-up |

The trees come from `ampoule/measurements/ampoule/adr-0056/make-trees.sh`. How to run them is in [the folder's README](../README.md).

## Test

`cargo test`, in under a second, on the developer's Mac (the local 5-minute group): both ways read the same files, bytes and checksum on a generated tree; every path is found; a missing path, a directory opened as a file, a closed descriptor and a damaged image each give their own error.
