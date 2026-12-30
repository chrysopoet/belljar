//! carboy-fs on the machine: the contracts of Source and Sink, an atomic snapshot, a mapping
//! checked before it is read, and resolution against the system's own `realpath`.

use std::fs::{self, File};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use belljar_image::Image;
use belljar_layer::walk::DirSource;
use belljar_layer::{FileSink, FsError, MappedImage};

fn snapshot(
    folder: &std::path::Path,
    image: &std::path::Path,
) -> Result<belljar_image::build::Snapshot, FsError> {
    belljar_layer::snapshot(&DirSource::new(folder), image)
}

fn snapshot_with(
    folder: &std::path::Path,
    image: &std::path::Path,
    threads: usize,
) -> Result<belljar_image::build::Snapshot, FsError> {
    belljar_layer::snapshot_with(&DirSource::new(folder), image, threads)
}
use belljar_testkit::image::{Cases, FakeTree, check_sink, image_of};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "carboy-fs-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_file_passes_the_sink_contract() {
    let dir = scratch("sink");
    let path = dir.join("image");
    let sink = FileSink::new(File::create(&path).unwrap());
    check_sink(&sink, &|| fs::read(&path).unwrap());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_snapshot_of_a_folder_has_the_digest_of_the_same_tree_in_memory() {
    let mut cases = Cases::portable(4);
    let tree = {
        let mut t = cases.tree(200);
        let others: Vec<Vec<u8>> = t
            .nodes()
            .iter()
            // What the machine cannot write is left out: an `Other`, and a symlink or a node off
            // Unix.
            .filter(|(_, n)| {
                use belljar_testkit::image::Node;
                matches!(n, Node::Other)
                    || (cfg!(not(unix))
                        && matches!(n, Node::Symlink(_) | Node::Fifo(_) | Node::Socket(_)))
            })
            .map(|(p, _)| p.clone())
            .collect();
        for p in others {
            t.remove(&p);
        }
        t
    };
    let dir = scratch("digest");
    tree.write_to(&dir.join("t")).unwrap();
    let made = snapshot(&dir.join("t"), &dir.join("t.img")).unwrap();
    let in_memory = image_of(&tree, 1);
    assert_eq!(made.digest, Image::open(&in_memory).unwrap().digest());
    let mapped = MappedImage::open(&dir.join("t.img")).unwrap();
    assert_eq!(mapped.image().digest(), made.digest);
    drop(mapped);
    // The same folder, packed again on another number of threads, gives the same file.
    snapshot_with(&dir.join("t"), &dir.join("again.img"), 1).unwrap();
    assert_eq!(
        fs::read(dir.join("t.img")).unwrap(),
        fs::read(dir.join("again.img")).unwrap()
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn concurrent_snapshot_writers_own_their_staging_files() {
    let dir = scratch("writers");
    let source = dir.join("tree");
    fs::create_dir(&source).unwrap();
    fs::write(source.join("a"), b"one").unwrap();
    let image = dir.join("t.img");
    let previous = snapshot(&source, &image).unwrap();
    let old = MappedImage::open(&image).unwrap();
    let other = dir.join(format!(".t.img.{}.partial", std::process::id()));
    fs::write(&other, b"another writer").unwrap();
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            start.wait();
            let missing = DirSource::new(dir.join("missing"));
            assert!(belljar_layer::snapshot_shared(&missing, &[], &image, 1).is_err());
        });
        start.wait();
        snapshot_with(&source, &image, 1).unwrap();
    });
    assert_eq!(fs::read(other).unwrap(), b"another writer");
    assert_eq!(old.image().digest(), previous.digest);
    drop(old);
    assert_eq!(
        MappedImage::open(&image).unwrap().image().digest(),
        previous.digest
    );
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 3);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_failed_snapshot_leaves_the_old_image_and_no_partial_file() {
    let dir = scratch("atomic");
    let mut t = FakeTree::new();
    t.file(b"a", b"one");
    t.write_to(&dir.join("t")).unwrap();
    let image = dir.join("t.img");
    let first = snapshot(&dir.join("t"), &image).unwrap();
    let err = snapshot(&dir.join("missing"), &image).unwrap_err();
    assert!(matches!(err, FsError::Build(_)));
    assert_eq!(
        MappedImage::open(&image).unwrap().image().digest(),
        first.digest
    );
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(left.len(), 2, "only the folder and the image: {left:?}");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_damaged_image_is_refused_when_it_is_mapped() {
    let dir = scratch("damaged");
    let mut t = FakeTree::new();
    t.file(b"a/b", b"bytes").file(b"c", b"more");
    t.write_to(&dir.join("t")).unwrap();
    let image = dir.join("t.img");
    snapshot(&dir.join("t"), &image).unwrap();
    let mut bytes = fs::read(&image).unwrap();
    // A row's parent points at itself: the header is sound, the tables are not.
    let entries = 256;
    bytes[entries + 64 + 12] = 1;
    fs::write(&image, &bytes).unwrap();
    assert!(MappedImage::open_unchecked(&image).is_ok());
    match MappedImage::open(&image) {
        Err(FsError::Image(belljar_image::Error::Damaged { .. })) => {}
        other => panic!("{:?}", other.map(|_| ())),
    }
    fs::write(&image, b"not an image").unwrap();
    assert!(matches!(
        MappedImage::open(&image),
        Err(FsError::Image(belljar_image::Error::NotAnImage))
    ));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn two_mappings_of_one_image_read_the_same_bytes() {
    let dir = scratch("twice");
    let mut t = FakeTree::new();
    t.file(b"x", &vec![9u8; 50_000]);
    t.write_to(&dir.join("t")).unwrap();
    snapshot(&dir.join("t"), &dir.join("t.img")).unwrap();
    let a = MappedImage::open(&dir.join("t.img")).unwrap();
    let b = MappedImage::open(&dir.join("t.img")).unwrap();
    assert_ne!(a.bytes().as_ptr(), b.bytes().as_ptr());
    let (ia, ib) = (a.image(), b.image());
    let (xa, xb) = (
        ia.find(b"x").unwrap().unwrap(),
        ib.find(b"x").unwrap().unwrap(),
    );
    assert_eq!(ia.content(&xa).unwrap(), ib.content(&xb).unwrap());
    // Windows does not delete a mapped file, so the mappings go first.
    drop((a, b));
    fs::remove_dir_all(&dir).unwrap();
}

/// carboy's resolution gives the entry the system's `realpath` gives, for every path of generated
/// trees, and reports a link that leaves the image as such.
#[cfg(unix)]
#[test]
fn resolution_gives_what_realpath_gives() {
    use belljar_image::{Last, Stop, resolve};
    use std::os::unix::ffi::OsStrExt;
    let mut cases = Cases::portable(9);
    for _ in 0..8 {
        let mut tree = cases.tree(150);
        let others: Vec<Vec<u8>> = tree
            .nodes()
            .iter()
            .filter(|(_, n)| **n == belljar_testkit::image::Node::Other)
            .map(|(p, _)| p.clone())
            .collect();
        for p in others {
            tree.remove(&p);
        }
        let dir = scratch("realpath");
        let root = dir.join("t");
        tree.write_to(&root).unwrap();
        let root = fs::canonicalize(&root).unwrap();
        snapshot(&root, &dir.join("t.img")).unwrap();
        let mapped = MappedImage::open(&dir.join("t.img")).unwrap();
        let image = mapped.image();
        let top = image.root().unwrap().number();
        for (path, node) in tree.nodes() {
            let host = fs::canonicalize(root.join(std::ffi::OsStr::from_bytes(path)));
            match resolve(&image, top, path, Last::Follow, None) {
                Ok(entry) => {
                    let host = host.unwrap_or_else(|e| panic!("{path:?}: {e}"));
                    let rel = host.strip_prefix(&root).unwrap();
                    assert_eq!(entry.path(), rel.as_os_str().as_bytes(), "{path:?}");
                }
                Err(Stop::Leaves { target, .. }) => {
                    assert!(target.starts_with(b"/"), "{node:?}");
                    if let Ok(h) = host {
                        assert!(!h.starts_with(&root), "{path:?} leaves the image");
                    }
                }
                Err(Stop::NotFound { .. }) | Err(Stop::Loop) | Err(Stop::AboveRoot) => {
                    // A dangling link, a loop, or a link above the folder: realpath fails, or
                    // leads outside the folder.
                    if let Ok(h) = host {
                        assert!(
                            !h.starts_with(&root),
                            "{path:?} resolved on the host to {h:?}"
                        );
                    }
                }
                Err(other) => panic!("{path:?}: {other:?}"),
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// Sets every file's modification time well in the past, so a refresh trusts it.
fn age(dir: &std::path::Path) {
    let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    for e in fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let t = e.file_type().unwrap();
        if t.is_dir() {
            age(&e.path());
        } else if t.is_file() {
            File::options()
                .write(true)
                .open(e.path())
                .unwrap()
                .set_modified(old)
                .unwrap();
        }
    }
}

#[test]
fn a_line_refreshes_by_walk_and_keeps_only_what_it_needs() {
    use belljar_image::build::Refresh;
    let dir = scratch("line");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    for i in 0..50 {
        tree.file(format!("many/{i}.txt").as_bytes(), &vec![b'x'; 2000]);
    }
    tree.write_to(&folder).unwrap();
    age(&folder);
    let line = belljar_layer::Line::new(dir.join("line"));
    let Refresh::Made(first) = line.refresh(&DirSource::new(&folder)).unwrap() else {
        panic!()
    };
    assert_eq!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Unchanged
    );

    fs::write(folder.join("many/3.txt"), b"changed").unwrap();
    let Refresh::Made(second) = line.refresh(&DirSource::new(&folder)).unwrap() else {
        panic!()
    };
    assert_eq!(second.base, Some(first.digest));
    assert_eq!(second.files_read, 1);
    let mapped = line.current().unwrap().unwrap();
    let image = mapped.image();
    image.verify().unwrap();
    assert_eq!(image.digest(), second.digest);
    let three = image.find(b"many/3.txt").unwrap().unwrap();
    assert_eq!(image.content(&three).unwrap(), b"changed");
    let four = image.find(b"many/4.txt").unwrap().unwrap();
    assert_eq!(image.content(&four).unwrap(), &vec![b'x'; 2000][..]);
    let images = fs::read_dir(dir.join("line"))
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".img")
        })
        .count();
    assert_eq!(images, 2, "the current image and its base");
    drop(mapped);

    // A rewrite with the same bytes changes only times: a new image with the same root digest,
    // which must not take the place of the base it keeps data in.
    fs::write(folder.join("many/4.txt"), vec![b'x'; 2000]).unwrap();
    let Refresh::Made(third) = line.refresh(&DirSource::new(&folder)).unwrap() else {
        panic!()
    };
    assert_eq!(third.digest, second.digest);
    let mapped = line.current().unwrap().unwrap();
    mapped.image().verify().unwrap();
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_line_lists_only_what_its_journal_says_and_walks_when_it_cannot() {
    use belljar_image::build::Refresh;
    use belljar_image::journal::WalkReason;
    use belljar_testkit::image::FakeJournal;
    let dir = scratch("line-journal");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    for d in 0..5 {
        tree.file(format!("d{d}/f").as_bytes(), b"x");
    }
    tree.write_to(&folder).unwrap();
    age(&folder);
    let source = DirSource::new(&folder);
    let journal = FakeJournal::new();
    let line = belljar_layer::Line::new(dir.join("line"));
    let first = line.refresh_from(&source, &journal).unwrap();
    assert_eq!(first.walked, Some(WalkReason::NoToken));

    fs::write(folder.join("d1/new"), b"1").unwrap();
    journal.changed(b"d1");
    // A change the journal does not report is not seen: the hint is trusted.
    fs::write(folder.join("d3/unreported"), b"2").unwrap();
    // Old times, so the racy rule does not read them again.
    age(&folder);
    let second = line.refresh_from(&source, &journal).unwrap();
    assert_eq!(second.walked, None);
    assert_eq!(second.hinted_folders, 1);
    let m = line.current().unwrap().unwrap();
    assert!(m.image().find(b"d1/new").unwrap().is_some());
    assert!(m.image().find(b"d3/unreported").unwrap().is_none());
    drop(m);

    // A drop walks, and finds it.
    journal.drop_events();
    let third = line.refresh_from(&source, &journal).unwrap();
    assert_eq!(third.walked, Some(WalkReason::Dropped));
    assert!(matches!(third.refresh, Refresh::Made(_)));
    let m = line.current().unwrap().unwrap();
    assert!(m.image().find(b"d3/unreported").unwrap().is_some());
    drop(m);

    // Nothing changed: no image, and the token moves on.
    let fourth = line.refresh_from(&source, &journal).unwrap();
    assert_eq!(fourth.refresh, Refresh::Unchanged);
    assert_eq!(fourth.walked, None);
    fs::remove_dir_all(&dir).unwrap();
}

fn changeset(bytes: &[u8], image: &Image<'_>) -> Vec<(Vec<u8>, String)> {
    let view = belljar_image::layer::LayerView::open(bytes, image).unwrap();
    view.verify().unwrap();
    let mut out = Vec::new();
    view.changes(&mut |p, c| {
        let detail = match c {
            belljar_image::layer::Change::File { size, .. } => {
                let mut b = vec![0u8; size as usize];
                view.read_at(p, 0, &mut b).unwrap();
                format!("{c:?} {b:?}")
            }
            other => format!("{other:?}"),
        };
        out.push((p.to_vec(), detail));
    })
    .unwrap();
    out
}

/// A crash leaves the folder untouched and the layer file as of its last whole flush, even in
/// the middle of a flush; pages not yet flushed are lost.
#[test]
fn a_crash_leaves_the_folder_untouched_and_the_last_flush_readable() {
    use belljar_image::layer::Capacity;
    use belljar_layer::{LayerFile, read_layer_file};
    let dir = scratch("layer-crash");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"src/main.rs", b"fn main() {}\n")
        .file(b"big", &vec![9u8; 40_000]);
    tree.write_to(&folder).unwrap();
    let before = snapshot(&folder, &dir.join("before.img")).unwrap();
    let mapped = MappedImage::open(&dir.join("before.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 256,
        path_bytes: 1 << 14,
        extents: 256,
        data_pages: 64,
    };
    let path = dir.join("layer");
    // A budget that never spills: only the flush puts pages in the file.
    let mut layer = LayerFile::create(&path, &image, cap, 64).unwrap();
    layer
        .apply(|l| l.write(b"src/main.rs", 0, b"fn main() { work() }\n", 1))
        .unwrap();
    layer
        .apply(|l| l.write(b"big", 20_000, &[1u8; 30_000], 1))
        .unwrap();
    layer
        .apply(|l| l.create_file(b"new.txt", 0o644, 1))
        .unwrap();
    layer
        .apply(|l| l.write(b"new.txt", 0, b"hello", 1))
        .unwrap();
    layer.flush().unwrap();
    let at_flush = changeset(&read_layer_file(&path).unwrap(), &image);
    assert_eq!(at_flush.len(), 3);

    // More work, then a crash in the middle of the next flush, and then more work not flushed.
    layer.apply(|l| l.remove(b"src/main.rs")).unwrap();
    layer
        .apply(|l| l.write(b"big", 0, &[2u8; 50_000], 1))
        .unwrap();
    layer
        .apply(|l| l.write(b"new.txt", 0, b"HELLO", 1))
        .unwrap();
    layer.flush_interrupted().unwrap();
    layer
        .apply(|l| l.create_file(b"lost.txt", 0o644, 1))
        .unwrap();
    drop(layer);

    let after_crash = changeset(&read_layer_file(&path).unwrap(), &image);
    assert_eq!(
        after_crash, at_flush,
        "the file reads as of the last whole flush"
    );
    drop(mapped);
    let again = snapshot(&folder, &dir.join("after.img")).unwrap();
    assert_eq!(again.digest, before.digest, "the folder is untouched");
    fs::remove_dir_all(&dir).unwrap();
}

/// A flush writes only the used parts of the tables, so a slot keeps what an earlier flush wrote
/// past them. After a rewind shrinks the layer, flushes into both slots, spilled pages and a flush
/// with no sync, the file still reads as exactly the layer in memory.
#[test]
fn a_flush_of_the_used_tables_reads_back_as_the_layer_after_it_shrinks() {
    use belljar_image::layer::Capacity;
    use belljar_layer::{LayerFile, read_layer_file};
    let dir = scratch("layer-used-tables");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"keep.txt", b"kept\n");
    tree.write_to(&folder).unwrap();
    snapshot(&folder, &dir.join("before.img")).unwrap();
    let mapped = MappedImage::open(&dir.join("before.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 512,
        path_bytes: 1 << 15,
        extents: 512,
        data_pages: 256,
    };
    let path = dir.join("layer");
    // A budget of two pages, so the writes spill.
    let mut layer = LayerFile::create(&path, &image, cap, 2).unwrap();
    let make = |layer: &mut LayerFile<'_, '_>, from: usize, to: usize| {
        for i in from..to {
            let p = format!("f{i:03}");
            layer
                .apply(|l| l.create_file(p.as_bytes(), 0o644, 1))
                .unwrap();
            layer
                .apply(|l| l.write(p.as_bytes(), 0, &vec![i as u8; 20_000], 1))
                .unwrap();
        }
    };
    make(&mut layer, 0, 3);
    let checkpoint = layer.checkpoint().unwrap();
    make(&mut layer, 3, 40);
    assert_eq!(layer.flush().unwrap(), 1);
    assert_eq!(
        changeset(&read_layer_file(&path).unwrap(), &image).len(),
        40
    );
    make(&mut layer, 40, 60);
    assert_eq!(layer.flush().unwrap(), 2);
    assert_eq!(
        changeset(&read_layer_file(&path).unwrap(), &image).len(),
        60
    );

    // Both slots now hold more rows than the layer will: a rewind to three files, then flushes
    // into each slot.
    layer.rewind(&checkpoint).unwrap();
    let in_memory = |layer: &mut LayerFile<'_, '_>| {
        let mut bytes = layer.memory_mut().clone();
        let total = layer.layout().total as usize;
        bytes.truncate(total);
        changeset(&bytes, &image)
    };
    make(&mut layer, 100, 101);
    let expected = in_memory(&mut layer);
    assert_eq!(expected.len(), 4);
    assert_eq!(layer.flush().unwrap(), 3);
    assert_eq!(
        changeset(&read_layer_file(&path).unwrap(), &image),
        expected
    );
    assert_eq!(layer.flush_unsynced().unwrap(), 4);
    let bytes = read_layer_file(&path).unwrap();
    assert_eq!(changeset(&bytes, &image), expected);
    let view = belljar_image::layer::LayerView::open(&bytes, &image).unwrap();
    assert_eq!(view.generation(), 4);
    drop(layer);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

fn files_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// ADR k7qa: the refresh right after a change reads the racy files again, finds them
/// equal, writes no image and leaves no temporary file; `current` records when it checked.
#[test]
fn a_refresh_right_after_a_change_keeps_the_image_when_racy_files_are_equal() {
    use belljar_image::build::Refresh;
    let dir = scratch("line-racy");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    for i in 0..20 {
        tree.file(format!("d/{i}.txt").as_bytes(), b"same");
    }
    tree.write_to(&folder).unwrap();
    let line = belljar_layer::Line::new(dir.join("line"));
    // Every file was modified just now, within the racy window of this image.
    assert!(matches!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Made(_)
    ));
    let before = files_in(&dir.join("line"));
    assert_eq!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Unchanged
    );
    assert_eq!(
        files_in(&dir.join("line")),
        before,
        "no image, no temporary file"
    );
    let current = fs::read_to_string(dir.join("line/current")).unwrap();
    assert!(current.lines().any(|l| l.starts_with("checked ")));
    // A racy file changed with the same size is still read and found.
    fs::write(folder.join("d/3.txt"), b"SAME").unwrap();
    assert!(matches!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Made(m) if m.files_read >= 1
    ));
    let m = line.current().unwrap().unwrap();
    let e = m.image().find(b"d/3.txt").unwrap().unwrap();
    assert_eq!(m.image().content(&e).unwrap(), b"SAME");
    drop(m);
    fs::remove_dir_all(&dir).unwrap();
}

/// ADR k7qa: a refresh cut after each of its steps, as a crash there leaves it,
/// leaves a `current` that names a whole image, the old one or the new one; the next refresh
/// finishes the work and keeps only the images it needs.
#[test]
fn a_crash_at_any_step_of_a_refresh_leaves_a_whole_current_image() {
    use belljar_layer::Cut;
    for cut in [
        Cut::ImageWritten,
        Cut::ImageSynced,
        Cut::ImageRenamed,
        Cut::CurrentWritten,
        Cut::CurrentRenamed,
    ] {
        let dir = scratch("line-cut");
        let folder = dir.join("tree");
        let mut tree = FakeTree::new();
        for i in 0..20 {
            tree.file(format!("d/{i}.txt").as_bytes(), b"one");
        }
        tree.write_to(&folder).unwrap();
        age(&folder);
        let line = belljar_layer::Line::new(dir.join("line"));
        line.refresh(&DirSource::new(&folder)).unwrap();
        let old = line.current().unwrap().unwrap().image().digest();
        fs::write(folder.join("d/5.txt"), b"two!").unwrap();
        age(&folder);
        let cut_line = belljar_layer::Line::new(dir.join("line")).cut_after(cut);
        assert!(cut_line.refresh(&DirSource::new(&folder)).is_err());
        let m = line.current().unwrap().expect("a current image");
        m.image().verify().unwrap();
        let digest = m.image().digest();
        drop(m);
        let new = snapshot(&folder, &dir.join("new.img")).unwrap().digest;
        assert!(digest == old || digest == new, "{cut:?}: a whole image");
        assert_eq!(digest == new, cut == Cut::CurrentRenamed, "{cut:?}");
        line.refresh(&DirSource::new(&folder)).unwrap();
        let m = line.current().unwrap().unwrap();
        assert_eq!(m.image().digest(), new, "{cut:?}: the next refresh");
        drop(m);
        let images = files_in(&dir.join("line"))
            .into_iter()
            .filter(|f| f.ends_with(".img"))
            .count();
        assert!(images <= 2, "{cut:?}: the current image and its base only");
        fs::remove_dir_all(&dir).unwrap();
    }
}

/// ADR k7qa: through a line, a token far behind is walked with its own reason, and
/// the walk finds what changed.
#[test]
fn a_line_walks_a_token_far_behind() {
    use belljar_image::journal::WalkReason;
    use belljar_testkit::image::FakeJournal;
    let dir = scratch("line-behind");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    for d in 0..5 {
        tree.file(format!("d{d}/f").as_bytes(), b"x");
    }
    tree.write_to(&folder).unwrap();
    age(&folder);
    let source = DirSource::new(&folder);
    let journal = FakeJournal::new();
    journal.set_replay_cost(38);
    let line = belljar_layer::Line::new(dir.join("line"));
    line.refresh_from(&source, &journal).unwrap();
    fs::write(folder.join("d2/new"), b"1").unwrap();
    age(&folder);
    journal.elsewhere(1_000_000);
    let r = line.refresh_from(&source, &journal).unwrap();
    assert_eq!(r.walked, Some(WalkReason::Behind));
    let m = line.current().unwrap().unwrap();
    assert!(m.image().find(b"d2/new").unwrap().is_some());
    drop(m);
    fs::remove_dir_all(&dir).unwrap();
}

/// A reader keeps the image it mapped while the line is refreshed, and a refresh never fails
/// because of it. The old image goes at the latest in the next refresh after the reader lets go.
#[test]
fn a_refresh_succeeds_while_a_reader_still_maps_the_old_image() {
    use belljar_image::build::Refresh;
    let dir = scratch("line-mapped");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"a.txt", b"one");
    tree.write_to(&folder).unwrap();
    let line = belljar_layer::Line::new(dir.join("line"));
    line.refresh(&DirSource::new(&folder)).unwrap();
    let held = line.current().unwrap().unwrap();
    fs::write(folder.join("a.txt"), b"two!").unwrap();
    assert!(matches!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Made(_)
    ));
    // The reader still sees its own image, and the line's current one is the new image.
    let a = held.image().find(b"a.txt").unwrap().unwrap();
    assert_eq!(held.image().content(&a).unwrap(), b"one");
    let now = line.current().unwrap().unwrap();
    let a = now.image().find(b"a.txt").unwrap().unwrap();
    assert_eq!(now.image().content(&a).unwrap(), b"two!");
    drop(now);
    drop(held);
    // With the reader gone, the next refresh leaves one image.
    fs::write(folder.join("a.txt"), b"three").unwrap();
    assert!(matches!(
        line.refresh(&DirSource::new(&folder)).unwrap(),
        Refresh::Made(_)
    ));
    let images = files_in(&dir.join("line"))
        .iter()
        .filter(|n| n.ends_with(".img"))
        .count();
    assert_eq!(images, 1, "only the current image is kept");
    fs::remove_dir_all(&dir).unwrap();
}

/// Memory a test owns, standing for a guest's: the layer file never holds it.
struct Outside(Box<[u8]>);

impl AsRef<[u8]> for Outside {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl AsMut<[u8]> for Outside {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

/// ADR k7qa: a layer in the caller's memory, written by another writer through carboy's `Layer`,
/// is spilled and flushed by the layer file as one of its own is. The spill gives the range it
/// wrote, which is the same in memory and in the file.
#[test]
fn a_layer_in_the_callers_memory_is_spilled_and_flushed_by_its_file() {
    use belljar_image::layer::{Capacity, Layer, LayerError, LayerLayout};
    use belljar_layer::{LayerFile, read_layer_file};
    let dir = scratch("layer-outside");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"a.txt", b"image bytes\n");
    tree.write_to(&folder).unwrap();
    snapshot(&folder, &dir.join("i.img")).unwrap();
    let mapped = MappedImage::open(&dir.join("i.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 1 << 12,
        extents: 64,
        data_pages: 16,
    };
    let total = LayerLayout::new(cap).unwrap().total as usize;
    let path = dir.join("layer");
    // A budget of two pages: the third page written asks for a spill.
    let mut file =
        LayerFile::create_in(&path, &image, cap, 2, Outside(vec![0u8; total].into())).unwrap();
    let page = belljar_image::PAGE as usize;
    let mut asked = None;
    for (i, fill) in [1u8, 2, 3].into_iter().enumerate() {
        let name = format!("f{i}");
        loop {
            // The other writer: the guest's sentry, here carboy's `Layer` over the same memory.
            let mut layer = Layer::reopen(&mut file_memory(&mut file).0, &image, 2).unwrap();
            let r = layer
                .create_file(name.as_bytes(), 0o644, 1)
                .or_else(|e| {
                    if e == LayerError::Exists {
                        Ok(())
                    } else {
                        Err(e)
                    }
                })
                .and_then(|_| layer.write(name.as_bytes(), 0, &vec![fill; page], 1));
            match r {
                Err(LayerError::NeedsSpill { first, count }) => {
                    let range = file.spill(first, count).unwrap();
                    let lay = file.layout();
                    assert_eq!(range.start, lay.data_off + u64::from(first) * page as u64);
                    assert_eq!(range.end - range.start, u64::from(count) * page as u64);
                    asked = Some((first, count));
                }
                other => break other.unwrap(),
            }
        }
    }
    assert!(asked.is_some(), "the budget of two pages asked for a spill");
    file.flush().unwrap();
    let bytes = read_layer_file(&path).unwrap();
    let got = changeset(&bytes, &image);
    assert_eq!(got.len(), 3, "the three files the other writer made");
    let view = belljar_image::layer::LayerView::open(&bytes, &image).unwrap();
    for (i, fill) in [1u8, 2, 3].into_iter().enumerate() {
        let mut b = vec![0u8; page];
        assert_eq!(
            view.read_at(format!("f{i}").as_bytes(), 0, &mut b).unwrap(),
            page
        );
        assert!(
            b.iter().all(|&x| x == fill),
            "file f{i} reads back its bytes"
        );
    }
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

/// The caller's memory of a layer file, as its other writer reaches it.
fn file_memory<'f>(file: &'f mut belljar_layer::LayerFile<'_, '_, Outside>) -> &'f mut Outside {
    file.memory_mut()
}

/// ADR k7qa: a layer's file that a flush wrote opens again to go on writing, as a run that starts
/// from an earlier run's layer does: it reads as of its last whole flush, a write after it
/// changes no page that flush recorded, and the next flushes take the other slot in turn. Its
/// pages may be read by carboy or left to a caller that maps them; a file over another image, or
/// one with no whole flush, is refused.
#[test]
fn a_flushed_layer_file_opens_again_and_goes_on() {
    use belljar_image::layer::{Capacity, LayerError, LayerLayout};
    use belljar_layer::{LayerFile, LayerFileError, Pages, read_layer_file};
    let dir = scratch("layer-open");
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"src/main.rs", b"fn main() {}\n")
        .file(b"big", &vec![9u8; 40_000]);
    tree.write_to(&folder).unwrap();
    snapshot(&folder, &dir.join("i.img")).unwrap();
    let mapped = MappedImage::open(&dir.join("i.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 256,
        path_bytes: 1 << 14,
        extents: 256,
        data_pages: 128,
    };
    let path = dir.join("layer");
    let mut first = LayerFile::create(&path, &image, cap, 2).unwrap();
    first
        .apply(|l| l.write(b"big", 0, &[1u8; 50_000], 1))
        .unwrap();
    first.apply(|l| l.create_file(b"a.txt", 0o644, 1)).unwrap();
    first.apply(|l| l.write(b"a.txt", 0, b"one", 1)).unwrap();
    assert_eq!(first.flush().unwrap(), 1);
    // Work after the flush is lost, as when a run ends without a flush.
    first.apply(|l| l.create_file(b"lost", 0o644, 1)).unwrap();
    drop(first);
    let at_flush = changeset(&read_layer_file(&path).unwrap(), &image);

    // The next run opens it, sees the first run's files, and writes over them.
    let mut second = LayerFile::open(&path, &image, 2).unwrap();
    let mut seen = vec![0u8; 3];
    second.apply(|l| l.read_at(b"a.txt", 0, &mut seen)).unwrap();
    assert_eq!(seen, b"one");
    assert!(matches!(
        second.apply(|l| l.stat(b"lost")),
        Err(LayerFileError::Layer(LayerError::NotFound))
    ));
    second
        .apply(|l| l.write(b"big", 16_384, &[2u8; 40_000], 2))
        .unwrap();
    second.apply(|l| l.remove(b"src/main.rs")).unwrap();
    let expected = {
        let total = second.layout().total as usize;
        let mut bytes = second.memory_mut().clone();
        bytes.truncate(total);
        changeset(&bytes, &image)
    };
    // The first flush's bytes are unchanged until the next flush says otherwise.
    assert_eq!(
        changeset(&read_layer_file(&path).unwrap(), &image),
        at_flush
    );
    assert_eq!(second.flush().unwrap(), 2);
    assert_eq!(
        changeset(&read_layer_file(&path).unwrap(), &image),
        expected
    );
    drop(second);

    // A third run leaves the pages to its caller, which reads them from the file itself.
    let lay = LayerLayout::new(cap).unwrap();
    let mut third = LayerFile::open_in(
        &path,
        &image,
        2,
        Outside(vec![0u8; lay.total as usize].into()),
        Pages::Left,
    )
    .unwrap();
    let spilled = third.spilled_bytes().unwrap();
    assert!(spilled.end > spilled.start);
    let on_disk = read_layer_file(&path).unwrap();
    let (from, to) = (spilled.start as usize, spilled.end as usize);
    third.memory_mut().0[from..to].copy_from_slice(&on_disk[from..to]);
    let mut big = vec![0u8; 56_384];
    third.apply(|l| l.read_at(b"big", 0, &mut big)).unwrap();
    assert!(big[..16_384].iter().all(|&b| b == 1));
    assert!(big[16_384..16_384 + 40_000].iter().all(|&b| b == 2));
    third.apply(|l| l.create_file(b"b.txt", 0o644, 3)).unwrap();
    assert_eq!(third.flush_unsynced().unwrap(), 3);
    drop(third);
    let reopened = LayerFile::open(&path, &image, 2).unwrap();
    drop(reopened);
    let last = changeset(&read_layer_file(&path).unwrap(), &image);
    assert_eq!(last.len(), expected.len() + 1);

    // A file over another image, or one never flushed, is not a layer to go on.
    let mut other_tree = FakeTree::new();
    other_tree.file(b"other", b"x");
    other_tree.write_to(&dir.join("other")).unwrap();
    snapshot(&dir.join("other"), &dir.join("o.img")).unwrap();
    let other = MappedImage::open(&dir.join("o.img")).unwrap();
    assert!(matches!(
        LayerFile::open(&path, &other.image(), 2),
        Err(LayerFileError::Layer(LayerError::NotALayer))
    ));
    let never = dir.join("never");
    drop(LayerFile::create(&never, &image, cap, 2).unwrap());
    assert!(matches!(
        LayerFile::open(&never, &image, 2),
        Err(LayerFileError::Layer(LayerError::NotALayer))
    ));
    assert!(matches!(
        LayerFile::open(&dir.join("missing"), &image, 2),
        Err(LayerFileError::Fs(FsError::Io { .. }))
    ));
    drop(other);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

/// ADR k7qa, shared images: an image of a line that takes a root and a pack in place is mapped with
/// its base, itself an image with shared images, and those images; another pack is refused.
#[test]
fn an_image_is_mapped_with_its_base_and_its_shared_images() {
    use belljar_image::build::{Previous, Refresh, refresh_shared, snapshot_shared};
    use belljar_image::journal::{Hint, WalkReason};
    use belljar_image::place::{ImageSource, Placed};
    use belljar_testkit::image::MemSink;

    let dir = scratch("shared");
    let write = |name: &str, bytes: Vec<u8>| {
        let path = dir.join(name);
        fs::write(&path, bytes).unwrap();
        path
    };
    let mut root_tree = FakeTree::new();
    root_tree.file(b"bin/sh", &vec![1u8; 40_000]);
    let mut pack_tree = FakeTree::new();
    pack_tree.file(b"bin/tool", &vec![2u8; 60_000]);
    let root_path = write("root.img", image_of(&root_tree, 1));
    let pack_path = write("pack.img", image_of(&pack_tree, 1));
    let other_path = write(
        "other.img",
        image_of(&root_tree.clone().file(b"x", b"x").clone(), 1),
    );
    let (root_map, pack_map) = (
        MappedImage::open(&root_path).unwrap(),
        MappedImage::open(&pack_path).unwrap(),
    );
    let (root, pack) = (root_map.image(), pack_map.image());
    let (rs, ps) = (ImageSource::new(&root, 0), ImageSource::new(&pack, 1));
    let mut own = FakeTree::new();
    own.file(b"data.bin", &vec![3u8; 30_000]);
    own.modified = (1_000_000, 0);

    let sink = MemSink::new();
    let placed = Placed::new(&rs)
        .at(b"opt/pack", &ps)
        .unwrap()
        .at(b"work", &own)
        .unwrap();
    snapshot_shared(&placed, &[root, pack], &sink, 1).unwrap();
    let first_path = write("first.img", sink.into_bytes());
    let first_map = MappedImage::open_with(&first_path, None, &[&root_path, &pack_path]).unwrap();
    let first = first_map.image();

    own.file(b"new.txt", b"new\n");
    let placed = Placed::new(&rs)
        .at(b"opt/pack", &ps)
        .unwrap()
        .at(b"work", &own)
        .unwrap();
    let sink = MemSink::new();
    let previous = Previous {
        image: &first,
        written: (2_000_000, 0),
    };
    let hint = Hint::Everything(WalkReason::NoToken);
    let Refresh::Made(made) =
        refresh_shared(previous, &hint, &[root, pack], &placed, &sink, 1).unwrap()
    else {
        panic!("a new image");
    };
    assert_eq!(made.base, Some(first.digest()));
    let next_path = write("next.img", sink.into_bytes());

    let mapped =
        MappedImage::open_with(&next_path, Some(&first_path), &[&root_path, &pack_path]).unwrap();
    let image = mapped.image();
    let read = |path: &[u8]| {
        image
            .content(&image.find(path).unwrap().unwrap())
            .unwrap()
            .to_vec()
    };
    assert_eq!(read(b"bin/sh"), vec![1u8; 40_000]);
    assert_eq!(read(b"opt/pack/bin/tool"), vec![2u8; 60_000]);
    assert_eq!(read(b"work/data.bin"), vec![3u8; 30_000]);
    assert_eq!(read(b"work/new.txt"), b"new\n");

    match MappedImage::open_with(&next_path, Some(&first_path), &[&root_path, &other_path]) {
        Err(FsError::Image(belljar_image::Error::WrongShared { digest })) => {
            assert_eq!(digest, pack.digest())
        }
        other => panic!("expected WrongShared, got {:?}", other.map(|_| ())),
    }
    match MappedImage::open_with(&next_path, None, &[&root_path, &pack_path]) {
        Err(FsError::Image(belljar_image::Error::NeedsBase { digest })) => {
            assert_eq!(digest, first.digest())
        }
        other => panic!("expected NeedsBase, got {:?}", other.map(|_| ())),
    }
    drop((mapped, first_map, root_map, pack_map));
    fs::remove_dir_all(&dir).unwrap();
}
