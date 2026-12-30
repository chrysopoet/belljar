# carboy spike 0b

The program and specs of [carboy ADR k7qa](../../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md). It reuses spike 0's image format and `pack` (path dependency on [`spike-0`](../spike-0/README.md)) and is thrown away when carboy's step 1 decides the real format. It is not a crate of carboy.

## The program

`spike-0b --help` prints its usage. Each command prints one JSON object, timed inside the program.

| Command | Does |
|---|---|
| `spike-0b read --variant V --image IMAGE [--threads N]` | Lists every folder and reads every file of the mapped image with the calls of variant `V`, and counts them. The checksum must equal the image's, or it exits with 3 |
| `spike-0b walk --list names\|stat\|bulk [--split folder\|file] [--threads N] [--read] TREE` | Walks a host folder for sizes, modes and times (`stat`: `read_dir` plus `fstatat`; `bulk`: `getattrlistbulk`, macOS only), optionally reading every file. `folder` (the default) gives a folder and its files to one thread, idle threads spinning; `file` queues a folder's listing and chunks of 256 of its files separately, idle threads waiting |
| `spike-0b index --image IMAGE` | Writes `IMAGE.sipidx`, the tagged SipHash table that `hash4-mapped` maps |
| `spike-0b flood --files N --collide K TREE` | Makes a tree of `N` files of 64 bytes, `K` of them named so that FNV-1a sends them to one slot of the image's table |
| `spike-0b pack [--threads N] [--align] TREE IMAGE` | Packs with a SHA-256 for each file, a Merkle root, a stored tagged SipHash index and the two number tables, data from a 16 KiB boundary, written and synced; `--align` starts each file of 16 KiB or more on a 16 KiB boundary. Times each part |

The variants: `floor` (no calls), `path4`, `hash4`, `dirrel4`, `byid4` (four calls for a file, found by binary search, by hash table, by folder and name, by entry number), `fused-path1`, `fused-hash1`, `fused-dirrel1`, `fused-byid1` (one call for a file), and `dirplus` (one call for a folder, with its files' bytes). The second sitting adds `hash4-sip` (keyed SipHash-1-3), `hash4-fnv-tag` and `hash4-sip-tag` (a tag of the hash in each slot), `hash4-sip-resume` (the hash continued from the folder's state with the name), `hash4-mapped` (the table mapped from `IMAGE.sipidx`), and `byid4-map`, `byid4-map-gaps`, `byid4-map-shuffled` (through a table from entry number to row, with numbers equal to rows, every other number unused, or shuffled). Each read also prints the table's probe lengths and the process's footprint. The misses, the number replay, snapshots and layer cost are measured with the `fsworkload` tool.

## The specs

| Spec | Measurement | Cells |
|---|---|---|
| `read-spec.toml` | `carboy-spike-0b-read` | the ten variants on `ws-100000` |
| `trees-spec.toml` | `carboy-spike-0b-trees` | seven variants on `ws-4k`, `ws-64k`, `ws-1m`, `ws-flat`, `ws-1000000` |
| `trees-host-spec.toml` | `carboy-spike-0b-trees-host` | the host's calls and spike 0's program on every tree. In order, not interleaved |
| `threads-spec.toml` | `carboy-spike-0b-threads` | `path4`, `hash4`, `fused-byid1` on 1 to 15 threads |
| `cold-spec.toml` | `carboy-spike-0b-cold` | five variants, `purge` before each run |
| `walk-spec.toml` | `carboy-spike-0b-walk` | the listings on 1 to 15 threads, with and without reads |
| `walk-cold-spec.toml` | `carboy-spike-0b-walk-cold` | six walks, `purge` before each run |
| `walk-trees-spec.toml` | `carboy-spike-0b-walk-trees` | five walks on `ws-flat`, `ws-1000000`, `ws-4k`. In order, not interleaved |
| `lookup-spec.toml` | `carboy-spike-0b-lookup` | the hash and number variants on `ws-100000`, `ws-1000000`, `ws-flat`, `ws-flood` |
| `processes-spec.toml` | `carboy-spike-0b-processes` | 1 to 15 processes on `ws-1000000`, the table built in each or mapped |
| `walk-split-spec.toml` | `carboy-spike-0b-walk-split` | the walk and read split by folder and by file, on 1 and 15 threads, four trees. In order |
| `pack-spec.toml` | `carboy-spike-0b-pack` | `pack` on every tree, with and without alignment. In order |
| `misses-spec.toml` | `carboy-spike-0b-misses` | six workloads under strace in a Linux container, read by `fsworkload trace` ([`workloads.sh`](workloads.sh), image from [`trace-image.sh`](trace-image.sh)) |
| `renumber-spec.toml` | `carboy-spike-0b-renumber` | the first-parent history of four repositories, and the build churn |
| `layer-spec.toml` | `carboy-spike-0b-layer` | the layer of a clean build, a rebuild, ten rebuilds and a git commit |

[`make-trees.sh`](make-trees.sh) makes `ws-4k`, `ws-64k`, `ws-1m`, `ws-flat` and `ws-flood` in `/tmp/carboy-spike-0b`, about 2.4 GB, and each spec's setup makes them and their images. `ws-100000` and `ws-1000000` come from `ampoule/measurements/ampoule/adr-0056/make-trees.sh`. [`churn.sh`](churn.sh) copies ledgerbook and the two products it depends on, builds it eleven times with one-line edits, commits, and snapshots the copy after each step with `fsworkload snapshot`. How to run a spec is in [the folder's README](../README.md).

A spec whose cells read trees of very different sizes runs its cells in order: a run that reads 1,000,000 files empties the page cache and the kernel's vnode cache for the cells after it.

## Test

`cargo test`, in under a second, on the developer's Mac (the local 5-minute group): every variant gives the same files, bytes and checksum, with one and with several threads, on a tree with an empty file and a file larger than the buffer; each variant makes the calls it says; a name is found among its folder's entries only; every listing, split and thread count gives the same files and facts; a missing folder fails and does not hang; a hash continued from a folder's state equals the whole path's; every numbering maps back to its row; a pack gives the same root for any thread count and a different one after a change;. Unix only: the program has not been built for Windows.
