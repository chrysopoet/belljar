# belljar-layer

## Saving checkpoints between sessions

Wrap a private `LayerFile` with `Recording::new`. Write through `apply`,
retain the positions returned by `checkpoint` and call `keep(store)`.
Save its 32-byte archive ID and retain the original image with any base
and shared images. Keep the store private, separate from working files
and on a filesystem with hard links. Only the publisher should create
entries in it. The working file stays with the caller.

Use `resume_kept(store, id, Some(position), fresh_path, &image, budget)`
for a private writable copy, or `None` for the latest flush. A destination
must be absent. A failed restore can leave a partial working file after
a process crash. Retry with a fresh path. Keep the archive and image
immutable while in use. The digest checks content and does not authenticate
who created it.

Archives share storage when the whole recording is identical, including
timestamps, generation and frozen pages. Equal visible files can have
different histories. Each save stages a full archive before publication.
Allow memory for the used pages, tables and checkpoint indexes during
save and restore. Resumed writable files use separate disk space.
See the consumer test
`identical_kept_layers_share_one_file_and_resume_private_checkpoints`.

Host filesystem adapter for `belljar-image` (formerly `carboy-fs` + `carboy-walk`, consolidated in [ADR hfk2](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md)): `DirSource` (in `walk` and re-exported at the crate root) for walking a host folder, an image file as the `Sink` of a snapshot (`FileSink`), an atomic `snapshot`, `MappedImage`, which maps an image file (with its base and its shared images) read-only and checks it before anything reads it, `Line`, the images of one folder over time, `LayerFile`, a layer and its file, and its forks, and `LayerTree`, a folder of layers kept as a tree. It depends on `belljar-image`, `memmap2` and, on Unix, `libc`. Its `unsafe` is the mappings, the `F_BARRIERFSYNC` call and the clone of a file (`clonefile` on macOS, the `FICLONE` ioctl on Linux).

| Item | Does |
|---|---|
| `snapshot(source, image)` | Packs `source` beside `image` under another name, syncs it, and renames it into place |
| `snapshot_shared(source, shared, image, threads)` | The same, taking the files `Source::shared` names from the shared images in place |
| `MappedImage::open(path)` | Maps and verifies an image, and asks the system to read ahead its tables; a damaged one is refused here |
| `MappedImage::open_unchecked(path)` | Maps and checks the header only, for an image already checked |
| `MappedImage::open_on(path, base)` | Maps and verifies an image with the base it keeps data in |
| `MappedImage::open_with(path, base, shared)`, `open_with_unchecked` | Maps and verifies an image with its base, if it names one, and the shared images it takes files from, in their order; each is mapped and verified too |
| `Line::new(dir)`, `refresh(source)`, `current()` | The images of one folder in `dir`: a snapshot first, then refreshes by walk; the current image mapped with its base |
| `Line::refresh_from(source, journal)` | A refresh that lists only what a `Journal` says changed since the token stored with the current image; `Refreshed` says whether it walked, and why |
| `Line::cut_after(step)` (`#[doc(hidden)]`) | For crash tests: a refresh stopped after a step, as a crash there leaves it |
| `LayerFile::create(path, image, capacity, budget)` | A layer in this process's memory and its file: `apply` an operation, spilling when asked; `flush` the file, or `flush_unsynced` for a file read at once and never kept; `checkpoint` and `rewind` |
| `LayerFile::create_in(path, image, capacity, budget, mem)` | The same over memory the caller owns, which another writer may change with `Layer` between calls; `spill` gives the range it wrote, the same in memory and in the file (ADR k7qa) |
| `LayerFile::open(path, image, budget)`, `open_in(path, image, budget, mem, pages)` | The file of a layer a flush wrote, opened again to go on writing it, as of its last whole flush; its data pages read into memory, or left to the caller to map (`Pages::Left`, `spilled_bytes`) (ADR k7qa) |
| `LayerFile::fork(kept, path, image, budget)` | A layer at `path` that goes on from the layer kept at `kept`, as of its last whole flush, apart from it and from every other fork: its file a copy-on-write clone of the kept one (`Sharing::Shared`), or a copy where the file system has none (`Sharing::Copied`) |
| `LayerFile::open_mapped(path, image, budget)` | A layer's file opened again as `open` does, its memory a private mapping of the file (`MappedLayer`), so no data page is read |
| `read_layer_file(path)` | A layer's file, to read with `LayerView`, after a crash too |
| `LayerTree::open(dir, image)` | A tree of layers over `image` in the folder `dir`, made if missing |
| `LayerTree::create(name, capacity, budget)`, `fork(from, name, budget)`, `open_layer(name, budget)` | A root layer, the first one the trunk; a layer that goes on from another (`LayerFile::fork`), with the pages it shares recorded; a layer opened again, mapped |
| `LayerTree::trunk()`, `adopt(name)`, `discard(name)` | The trunk; a branch made the trunk with one record written; a layer and every layer under it removed, leaves first, never the trunk (`TreeError::HoldsTrunk`) |
| `LayerTree::usage()`, `collectable(budget)` | The disk of each layer and of the tree, each page shared counted once; the layers to discard, in order, to fit a budget, which it does not remove |
| `LayerTree::strays()` | Files of the folder that are not the tree's, left by a crash, for the caller to remove |
| `ExtentFile::write(path, extents)` | A file of named extents (`belljar-image`'s `extents` format), written beside `path`, synced and renamed into place; a 16 KiB page of zeros is left as a hole |
| `ExtentFile::open(path)` | Opens and checks the whole file: its layout, its digest and the zero padding; a damaged one is refused here (`ExtentFileError::Format`) |
| `ExtentFile::open_unchecked(path)` | Opens and checks the layout alone, for a file already checked; `extents()`, `file()` to map from, `read(extent)` |
| `FileSink` | The `Sink` on the machine, for a caller that composes its own snapshot |

- **A line's folder** holds `<generation>-<digest>.img` files and `current`: `key value` lines naming the `image`, its `base`, the journal `token` taken before the walk that made it, and the time `checked` when that refresh started. Only those two images are kept.
- **Writes are ordered, not forced:** an image and `current` are synced with `F_BARRIERFSYNC` on macOS (`sync_data` elsewhere) before each rename, so a crash never leaves a `current` that names a torn image; a power loss may lose the newest image, and the next refresh makes it again (ADR k7qa).
- **A racy file is read again** when it was modified within 2 s before the image was written; equal bytes keep the image, so a refresh right after a change writes nothing (ADR k7qa).
- **A file that changes while it is read** fails the snapshot with `BuildError::Changed`; the old image stays.
- **An image is never written in place,** so a mapping never sees its file change. Neither is a file of extents.
- **A layer's file** mirrors its memory page for page; a spill needs no sync, since it writes past every page the last flush recorded; a flush counts the pages it writes as spilled, then writes the used parts of the tables to the other slot and the header last, each step ordered by the image's sync, so a crash leaves the last whole flush. `flush_unsynced` writes the same with no sync. Measured with `measurements/layers/layer-flush.toml` (measurement `carboy-layer-flush`).
- **A fork** is made at `<path>.fork` and renamed to `path`. Nothing may flush the kept layer while a fork of it is made, nor change or shorten a fork's file while it is open. A fork's memory counts only the pages it wrote; its disk, on APFS, only the pages it flushed. Measured with `measurements/layers/fork.toml` (measurement `carboy-fork`, macOS only).
- **A tree's folder** holds `<name>.layer`, the record `<name>.node` of each layer (`parent`, `number`, `from` and `inherit` lines, `carboy::tree::Node`) and `tree` (`trunk` and `next` lines). Records are written beside their place, synced in order and renamed into place; a number is taken and written before its layer is made. One `LayerTree` at a time changes a folder. A layer's use is as of its last flush, read from its header. Measured with `measurements/layers/tree.toml` (measurement `carboy-tree`, macOS only), against the layer files alone. Collection over a long session of forks under a disk budget is measured with `measurements/layers/session.toml` (measurement `carboy-session`, macOS only), against the same session without collection.
- **Windows:** the tables are not read ahead, as `memmap2` gives that advice on Unix only. Its tests pass under Wine (`crosscheck`), which is not Windows: Windows itself is not verified. A mapped file cannot be deleted as a folder's contents are there, so a mapping is dropped before its folder is removed.

## Measurements

`measurements/layers/measure.rs` is the program behind the figures of ADR k7qa and of the open questions (`pack`, `open`, `read`, `host`, `refresh` with `--journal`, `--touch-count`, `--racy-count` and `--behind`, `checkpoint`, `replay-trace`), run by the ledgerbook specs in the organisation's `measurements/carboy/`.

`make-tree` and `diff` measure the changeset between two images against its rejected alternatives and a walk that compares stats, on a tree of 100,000 files (ADR 3tun); `measurements/layers/diff.toml` is their ledgerbook spec, run from the checkout.

`measurements/erofs/` times the sidecar that a Linux kernel mounts (crate [`belljar-erofs`](../belljar-erofs/README.md), which writes it).
