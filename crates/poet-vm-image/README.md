# poet-vm-image

The image and layer core: the snapshot image format, its reader, path resolution and the read set, with no standard library and no allocation; and, behind the `std` feature, building an image through the `Source` and `Sink` ports. It depends on no other workspace crate; with `std` it takes `sha2`.

Consolidated into poet-vm in [ADR hfk2](../../docs/adr/process-vm-architecture.md) (formerly `carboy`).

## Interface

| Item | Does |
|---|---|
| `Layout::from_header(header)` | Parses and validates a 256-byte image header without reading the rest of the file |
| `Image::open(bytes)` | Reads the header and checks where every region lies, in constant time |
| `Image::verify()` | Checks every entry, table and reference, once, in time proportional to the image |
| `Image::find(path)`, `find_child(folder, name)` | A normalised path, or a name in a folder, through the stored path index |
| `Image::entry(number)` | An entry by its entry number |
| `Image::list(folder)`, `parent(entry)` | A folder's entries in name order; an entry's folder |
| `Image::read_at`, `content`, `link_target`, `data_range` | A file's bytes into a buffer or borrowed; a symlink's target; where data lies |
| `Image::digest()` | The root digest |
| `resolve(image, from, path, last, reads)` | Follows `.`, `..` and symlinks within the image; answers with the entry or a `Stop`. A path of one name is one search of its folder, and the path is borrowed only for the call |
| `ReadSet` | One bit for each entry number and the hashes of missing paths, in memory the caller gives. `new` keeps every miss in order. `distinct` keeps one copy per hash in a fresh zeroed table. Both count every lookup that missed with `miss_count`. |
| `Image::open_on(bytes, base)`, `base()` | An image whose unchanged files' data is in a base image; the base it needs |
| `Image::open_with(bytes, base, shared)`, `shared_count()`, `shared_digest(k)` | An image with its base and the shared images it takes files from, in their order; the shared images it needs. `NeedsShared` or `WrongShared` with the digest |
| `Image::open_tables(bytes)` | An image's tables without its base or shared images, for an image given as another's base: its own data reads, the rest is `NeedsBase` or `NeedsShared` |
| `build::snapshot(source, sink)` | Makes an image (`std`) |
| `build::snapshot_shared(source, shared, sink, threads)`, `refresh_shared(previous, hint, shared, source, sink, threads)` | An image that takes the files `Source::shared` names from whole images in place, with the root digest of a copy; `SharedMismatch`, `SharedNotWhole` (`std`) |
| `place::ImageSource`, `place::Placed` | An image as a `Source` whose files are shared; sources placed at paths over a root source, the folders that lead to them made (`std`) |
| `build::digest(source)` | The root digest an image of `source` would have, with no image written (`std`) |
| `layer::Layer` | A layer over an image, in memory the caller gives: `create_file`, `mkdir`, `symlink`, `make_fifo`, `make_socket`, `write`, `truncate`, `chmod`, `set_time`, `remove`, `rename` (a folder the layer made, too), and reads through it; each change takes its time from the caller; `NeedsSpill` past the budget |
| `Layer::checkpoint`, `rewind` | A copy of the layer's index into caller memory, and restoring one; a rewind rebuilds the folder index (ADR k7qa) |
| `tree::Node`, `Head`, `Segment` | The records of a tree of layers and their text: a layer's number, its parent's and the page ranges it took with its clone, by the layer that wrote them; the trunk and the next number. `Node::is_under`: the trunk is under no layer (`std`) |
| `tree::discard_order`, `usage`, `collect` | The layers a discard removes, leaves first; the disk of each layer and of the tree, a page held by several counted once; the layers to discard to fit a budget, those no other shares first, then the oldest, never the trunk (`std`) |
| `diff(before, after, f)` | The changeset between two images, in the form `LayerView::changes` gives: each path new, removed, of another kind, or with other content, mode or symlink target, whatever its times. Reads the images' tables only, and skips each folder whose digest is the same in both, so it costs what changed; any two images, of one line or not |
| `layer::LayerView` | Reads a layer's bytes, untrusted: `verify`, `changes` (the changeset), and reads; `find_image_bytes(path)`, the image's own bytes of a file the layer has not written, to map in place of a copy |
| `extents::Extents`, `head_len`, `layout`, `write_head` | A file of extents: named runs of bytes, each on a 16 KiB page, with one digest over them all; the head is checked by arithmetic, as an image's |
| `extents::Hasher` | The digest of a file of extents, fed its head and its extents in order (`std`) |
| `journal::Journal`, `Hint`, `Token` | The port of a change journal: a token, and what changed since one (with the walk's size, so a token far behind is walked), or a walk with its reason (`std`) |
| `build::refresh_hinted(previous, hint, source, sink, threads)` | A refresh that lists only the folders a hint leaves untrusted (`std`) |
| `build::refresh(previous, source, sink)` | Makes the next image of a line by walking `source`: unchanged files unread, numbers kept, unchanged bytes left in the base; `Refresh::Unchanged` when nothing differs (`std`) |

Errors are `Error` (reading), `Stop` (resolving), `build::BuildError` (making) and `tree::TreeError` (a tree of layers), each matched by its variant.

## The format, version 2

All integers little-endian; every position an offset from the image's start. The layout is fixed by the counts in the header, so a reader checks it with arithmetic.

| Region | Holds |
|---|---|
| Header, 256 bytes | `POETVMIM`, version 2, flags 0, entry count, number count, path bytes, index slots, data bytes, root digest (32), index key (16), base root digest (32, zeros for none), base data bytes, shared images (4, at most 16), zeros |
| Entries, 64 bytes a row | number, kind (1 file, 2 folder, 3 symlink, 4 FIFO, 5 socket's node), flags (1: data in the base, 2: data in a shared image), the shared image's index (2), mode, parent row, first entry row, entry count, path offset and length, size, data offset, modification time |
| Numbers, 4 bytes each | the row of each entry number, or `u32::MAX` for none; 8-byte aligned end |
| Digests, 32 bytes a row | each row's digest |
| Stats, 24 bytes a row | the host's inode, the change time (seconds, nanoseconds); what a refresh compares, in no digest |
| Paths | every normalised path, in row order; 8-byte aligned end |
| Path index, 8 bytes a slot | high 32 bits of the keyed SipHash-1-3 of the path, then the entry number; all ones when empty. Slots: a power of two, at least twice the entries |
| Shared images, 40 bytes a row | each shared image's root digest and data bytes, in order; no room with none |
| Data, from a 16 KiB boundary | file contents and symlink targets in row order; a file of 16 KiB or more starts on a 16 KiB boundary, and the next file starts on a 4 KiB boundary after it, so the rest of its last 4 KiB is zero. An entry flagged in base points into the base's data instead, and one flagged in a shared image into that image's |

- **Rows** are breadth first from the root, row 0, so each folder's entries are together and sorted by name bytes.
- **Digests:** a file's is the SHA-256 of its bytes; a symlink's is the SHA-256 of `poet-vm-symlink-1\0` and its target; a node's (a FIFO or a socket's node, which holds no data) is the SHA-256 of `poet-vm-node-1\0` and its kind's byte; a folder's is the SHA-256 of `poet-vm-folder-1\0` and, for each entry, its kind, mode, name length, name and digest. The root digest is the root folder's. Times are not in any digest.
- **The index key** is the first 16 bytes of the SHA-256 of `poet-vm-index-key-1\0` and the root digest.
- **A shared image** is whole: no base and no shared image of its own. A file of a composed image has the digest it has anywhere, so the root digest is a copy's.
- **A base** has no base of its own, so a reader opens at most two files.
- **One format on every host:** names are bytes, case-sensitive; a symlink's mode is stored as 0777 and the root's as 0755.

## The layer format, version 2

Every region starts on a 16 KiB page; the sizes come from the `Capacity` in the header.

| Region | Holds |
|---|---|
| Header, page 0 | `POETVMLY`, version 2, the image's root digest, the capacity, the counts used, the shared page, the next entry number, the pages spilled, the generation, where the tables are, the pages frozen by a checkpoint |
| Rows, 64 bytes | number, kind, flags (whiteout, base, small), mode, path offset and length, first extent, size, base length, base entry number, small slot (page, 2-byte offset, 2-byte room), the next row of the same folder plus one, modification time in nanoseconds |
| Paths | the rows' paths |
| Path index, 4 bytes a slot | row + 1, keyed SipHash-1-3 of the path with the image digest's first 16 bytes; 0 when empty |
| Folder index, 4 bytes a slot | the newest row of each folder, plus one; keyed hash of the folder's path. Not copied by a checkpoint: a rewind rebuilds it (ADR k7qa) |
| Extents, 16 bytes | file page, layer page, count, next extent |
| Data pages | file pages, and shared pages of small files and symlink targets |

In a file, the tables are in one of two slots: in place, or after the data pages; the header names the one of the last flush. A flush writes only the used parts of the tables (`Layer::used_tables`), so a slot may hold an earlier flush's bytes past what the header counts, which no reader reads. `FileHeader::read` reads a file's header page, `FileHeader::used_tables` the used parts its counts give, for a reader that copies only those (ADR 37g4), and `Layer::resume_file` takes the layer up from its file, to go on writing it.

## The file of extents, version 1

Named runs of bytes another product keeps, such as a snapshot of memory; `poet-vm-image` knows nothing of what they mean.

| Region | Holds |
|---|---|
| Header, 64 bytes | `POETVMXT`, version 1, 4 zero bytes, the count of extents, the file's length, the SHA-256 |
| Table, 16 bytes a row | the extent's name (a `u64` its caller chooses) and its length; names in strictly rising order |
| Extents | each at the first 16 KiB boundary after the table or the extent before; the bytes between are zero |

The digest is the SHA-256 of the line `poet-vm extents 1`, the header's first 32 bytes, the table and every extent's bytes in order. No offset is stored: the reader works each one out from the lengths.

## Building for a guest

```sh
cargo build -p poet-vm-image --no-default-features --target aarch64-unknown-none
```

With rustup's toolchain and that target installed. It proves the reader needs no standard library and no allocator.

## Tests

The image, resolution and diff tests use `poet-vm-testkit::image`'s generated trees; the diff is checked against the layer's changeset for the same writes. The fuzz test of the reader is `tests/damage.rs`: a short run in the normal suite, the long one ignored, in the local 30-minute group (`cargo test -p poet-vm-image --release --test damage -- --ignored`).
