//! ADR e86t: a tree of layers in a folder. Forks are kept with the pages they share, a branch is
//! adopted as the trunk with no copy, a discard drops a layer and every layer under it, and the
//! usage and the collection are worked out from the records and the layers' headers.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use poet_vm_image::layer::{Capacity, LayerError};
use poet_vm_image::tree::TreeError;
use poet_vm_image::{Image, PAGE};
use poet_vm_layer::walk::DirSource;
use poet_vm_layer::{LayerFile, LayerFileError, LayerTree, LayerTreeError, MappedImage, Sharing};
use poet_vm_testkit::image::FakeTree;

const CAP: Capacity = Capacity {
    entries: 256,
    path_bytes: 1 << 14,
    extents: 256,
    data_pages: 256,
};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "carboy-tree-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn image_in(dir: &Path) -> MappedImage {
    let folder = dir.join("src");
    let mut tree = FakeTree::new();
    tree.file(b"src/main.rs", b"fn main() {}\n")
        .file(b"big", &vec![9u8; 40_000]);
    tree.write_to(&folder).unwrap();
    poet_vm_layer::snapshot(&DirSource::new(&folder), &dir.join("i.img")).unwrap();
    MappedImage::open(&dir.join("i.img")).unwrap()
}

fn put<M: AsRef<[u8]> + AsMut<[u8]>>(layer: &mut LayerFile<'_, '_, M>, path: &[u8], bytes: &[u8]) {
    if matches!(
        layer.apply(|l| l.stat(path)),
        Err(LayerFileError::Layer(LayerError::NotFound))
    ) {
        layer.apply(|l| l.create_file(path, 0o644, 1)).unwrap();
    }
    layer.apply(|l| l.write(path, 0, bytes, 2)).unwrap();
}

fn read<M: AsRef<[u8]> + AsMut<[u8]>>(layer: &mut LayerFile<'_, '_, M>, path: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 1 << 20];
    let n = layer.apply(|l| l.read_at(path, 0, &mut out)).unwrap();
    out.truncate(n);
    out
}

/// The names of the files in `dir`, in order.
fn listing(dir: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    names.sort();
    names
}

#[track_caller]
fn refused(e: Result<(), LayerTreeError>) -> TreeError {
    tree_error(e.unwrap_err())
}

#[track_caller]
fn tree_error(e: LayerTreeError) -> TreeError {
    match e {
        LayerTreeError::Tree(e) => e,
        other => panic!("not a refusal of the tree: {other}"),
    }
}

/// A trunk `t` that wrote `kib` KiB and flushed it.
fn trunk_with<'i, 'a>(tree: &LayerTree<'i, 'a>, kib: usize) {
    let mut t = tree.create("t", CAP, 2).unwrap();
    put(&mut t, b"trunk.bin", &vec![5u8; kib << 10]);
    put(&mut t, b"a.txt", b"trunk");
    t.flush().unwrap();
}

#[test]
fn a_branch_is_adopted_and_the_old_trunk_is_discarded_with_the_rest() {
    let dir = scratch("adopt");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let tree = LayerTree::open(&dir.join("layers"), &image).unwrap();
    assert_eq!(tree.trunk().unwrap(), None);
    trunk_with(&tree, 100);
    assert_eq!(tree.trunk().unwrap().as_deref(), Some("t"));

    for (from, name) in [("t", "a"), ("t", "b"), ("a", "c")] {
        let (mut layer, _) = tree.fork(from, name, 2).unwrap();
        put(&mut layer, b"a.txt", format!("{name:>5}").as_bytes());
        layer.flush().unwrap();
    }

    tree.adopt("a").unwrap();
    assert_eq!(tree.trunk().unwrap().as_deref(), Some("a"));
    // Adopting again changes nothing.
    tree.adopt("a").unwrap();

    let removed = tree.discard("t").unwrap();
    assert_eq!(removed, ["b", "t"]);
    for name in ["t", "b"] {
        assert!(!tree.path(name).exists());
    }
    assert!(tree.strays().unwrap().is_empty());

    // The adopted branch and its child are as they were, the trunk's pages and their own.
    for name in ["a", "c"] {
        let mut layer = tree.open_layer(name, 2).unwrap();
        assert_eq!(read(&mut layer, b"a.txt"), format!("{name:>5}").as_bytes());
        assert_eq!(read(&mut layer, b"trunk.bin"), vec![5u8; 100 << 10]);
        assert!(read(&mut layer, b"src/main.rs").starts_with(b"fn main"));
    }
    let names: Vec<String> = tree
        .usage()
        .unwrap()
        .layers
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(names, ["a", "c"]);

    // A tree opened again from the folder is the same tree.
    let again = LayerTree::open(&dir.join("layers"), &image).unwrap();
    assert_eq!(again.trunk().unwrap().as_deref(), Some("a"));
    assert_eq!(again.discard("c").unwrap(), ["c"]);
    // Windows removes no folder that holds a mapped file.
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_tree_refuses_what_it_cannot_do_and_changes_nothing() {
    let dir = scratch("refuse");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let tree = LayerTree::open(&dir.join("layers"), &image).unwrap();
    trunk_with(&tree, 20);
    tree.fork("t", "a", 2).unwrap();
    let before = listing(&dir.join("layers"));

    assert_eq!(
        refused(tree.create("../x", CAP, 2).map(drop)),
        TreeError::BadName
    );
    assert_eq!(
        refused(tree.create("", CAP, 2).map(drop)),
        TreeError::BadName
    );
    assert_eq!(
        refused(tree.create("a", CAP, 2).map(drop)),
        TreeError::Taken
    );
    assert_eq!(refused(tree.fork("t", "a", 2).map(drop)), TreeError::Taken);
    assert_eq!(
        refused(tree.fork("x", "y", 2).map(drop)),
        TreeError::NotFound
    );
    assert_eq!(refused(tree.adopt("x")), TreeError::NotFound);
    assert_eq!(refused(tree.discard("x").map(drop)), TreeError::NotFound);
    assert_eq!(
        refused(tree.open_layer("x", 2).map(drop)),
        TreeError::NotFound
    );
    // The trunk cannot be discarded, nor can the layers it is under.
    assert_eq!(refused(tree.discard("t").map(drop)), TreeError::HoldsTrunk);

    assert_eq!(before, listing(&dir.join("layers")));

    // An adopted trunk is under no layer: the one it came from goes alone, and it stays.
    tree.fork("a", "b", 2).unwrap();
    tree.adopt("b").unwrap();
    assert_eq!(refused(tree.discard("b").map(drop)), TreeError::HoldsTrunk);
    assert_eq!(tree.discard("t").unwrap(), ["a", "t"]);
    assert!(tree.path("b").exists());
    tree.open_layer("b", 2).unwrap();
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn forks_count_the_pages_they_share_once() {
    let dir = scratch("usage");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let tree = LayerTree::open(&dir.join("layers"), &image).unwrap();
    trunk_with(&tree, 1024);
    let alone = tree.usage().unwrap();
    assert_eq!(alone.layers.len(), 1);
    let trunk_bytes = alone.total_bytes;
    assert!(trunk_bytes >= 1024 << 10);

    let mut sharing = Vec::new();
    for i in 0..8 {
        let (mut fork, how) = tree.fork("t", &format!("f{i}"), 2).unwrap();
        put(&mut fork, b"own.bin", &[i as u8; 3 * PAGE as usize]);
        fork.flush().unwrap();
        sharing.push(how);
    }
    let usage = tree.usage().unwrap();
    let total_own: u64 = usage.layers.iter().map(|l| l.own_bytes).sum();
    assert_eq!(usage.layers.len(), 9);
    if sharing.iter().all(|s| *s == Sharing::Shared) {
        // The trunk's pages are counted once: the forks add their own writes and little more.
        let trunk = &usage.layers[0];
        assert_eq!(trunk.name, "t");
        assert!(trunk.shared_bytes >= 1024 << 10);
        for fork in &usage.layers[1..] {
            assert!(fork.own_bytes >= 3 * PAGE, "{fork:?}");
            assert!(fork.own_bytes < trunk_bytes / 4, "{fork:?}");
            assert!(fork.shared_bytes >= 1024 << 10, "{fork:?}");
        }
        assert!(usage.total_bytes < trunk_bytes + 8 * trunk_bytes / 4);
        assert_eq!(usage.total_bytes, total_own + trunk.shared_bytes);
    } else {
        // Copies share nothing: each counts the whole file it holds.
        assert!(usage.layers.iter().all(|l| l.shared_bytes == 0));
        assert_eq!(usage.total_bytes, total_own);
        assert!(usage.total_bytes >= 9 * (1024 << 10));
    }

    // Collection lists only layers that are not the trunk, and never more than it needs.
    let none = tree.collectable(u64::MAX).unwrap();
    assert!(none.layers.is_empty() && none.fits);
    let some = tree.collectable(usage.total_bytes - 1).unwrap();
    assert_eq!(some.layers.len(), 1);
    assert!(some.fits && some.after_bytes < some.before_bytes);
    let all = tree.collectable(0).unwrap();
    assert_eq!(all.layers.len(), 8);
    assert!(!all.layers.iter().any(|l| l == "t"));
    assert!(!all.fits);
    for name in &all.layers {
        tree.discard(name).unwrap();
    }
    assert_eq!(tree.usage().unwrap().total_bytes, trunk_bytes);
    drop(mapped);
    // Known failure under Wine (crosscheck's Windows run): this removal is refused with
    // os error 5, and not every time. A `WINEDEBUG=+file` trace of a failing run shows
    // `discard` deleting `f0.layer` like the other seven layers (delete on close, no error),
    // yet the folder still lists it and its removal is denied. With `+server` added the run is
    // slower and passes, so it is a race in wineserver, which closes files through a device
    // request after `CloseHandle` returns. Not verified on Windows itself.
    fs::remove_dir_all(&dir).unwrap();
}

// A single descriptor remains free. Taking the number succeeds, but reading
// the fork header while its mapped file is still open needs a second one.
#[cfg(target_os = "macos")]
#[test]
fn fork_failure_controls() {
    if std::env::var_os("CARBOY_LIMIT_FORK").is_none() {
        let out = std::process::Command::new("sh")
            .args([
                "-c",
                "ulimit -n 64 && exec \"$1\" --exact fork_failure_controls --nocapture",
                "sh",
            ])
            .arg(std::env::current_exe().unwrap())
            .env("CARBOY_LIMIT_FORK", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(String::from_utf8_lossy(&out.stdout).contains("1 passed"));
        return;
    }

    let dir = scratch("fork-limit");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let layers = dir.join("layers");
    let tree = LayerTree::open(&layers, &image).unwrap();
    trunk_with(&tree, 20);
    let head = || {
        poet_vm_image::tree::Head::parse(&fs::read_to_string(layers.join("tree")).unwrap()).unwrap()
    };
    let before = head();
    let mut files = Vec::new();
    loop {
        match fs::File::open("/dev/null") {
            Ok(f) => {
                assert!(files.len() < 64, "missing child descriptor limit");
                files.push(f);
            }
            Err(e) => {
                assert_eq!(e.raw_os_error(), Some(libc::EMFILE));
                break;
            }
        }
    }
    drop(files.pop().unwrap());
    let failure = tree.fork("t", "r25b0", 2).map(drop).unwrap_err();
    drop(files);
    let LayerTreeError::File(LayerFileError::Fs(poet_vm_layer::FsError::Io {
        path, detail, ..
    })) = failure
    else {
        panic!("expected descriptor exhaustion, got {failure:?}");
    };
    assert_eq!(path, layers.join("r25b0.layer"));
    assert!(
        detail.contains(&format!("os error {}", libc::EMFILE)),
        "{detail}"
    );
    assert_eq!(head().next, before.next + 1);
    assert!(tree.strays().unwrap().is_empty());
    assert!(!layers.join("r25b0.layer").exists());
    assert!(!layers.join("r25b0.node").exists());
    tree.fork("t", "r25b0", 2).unwrap();

    // Damage a disposable child. The same missing files and consumed number
    // can also come from a bad snapshot, with a different typed error.
    fs::write(layers.join("r25b0.layer"), vec![0; PAGE as usize]).unwrap();
    let damaged = tree.fork("r25b0", "bad", 2).map(drop).unwrap_err();
    assert!(
        matches!(damaged, LayerTreeError::File(LayerFileError::Layer(_))),
        "{damaged:?}"
    );
    assert_eq!(head().next, before.next + 3);
    assert_eq!(head().trunk, before.trunk);
    assert!(!layers.join("bad.layer").exists());
    assert!(!layers.join("bad.node").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn strays_and_damaged_records_are_reported_not_guessed() {
    let dir = scratch("strays");
    let mapped = image_in(&dir);
    let image: Image<'_> = mapped.image();
    let layers = dir.join("layers");
    let tree = LayerTree::open(&layers, &image).unwrap();
    trunk_with(&tree, 20);
    tree.fork("t", "a", 2).unwrap();
    assert!(tree.strays().unwrap().is_empty());

    // A layer with no record and a record never renamed into place are strays.
    fs::write(layers.join("lost.layer"), b"x").unwrap();
    fs::write(layers.join("a.node.tmp"), b"x").unwrap();
    assert_eq!(
        tree.strays().unwrap(),
        [layers.join("a.node.tmp"), layers.join("lost.layer")]
    );
    // Their names are not free.
    assert_eq!(
        tree_error(tree.create("lost", CAP, 2).map(drop).unwrap_err()),
        TreeError::Taken
    );

    // A damaged record is refused, and so is every reading of the whole tree.
    fs::write(layers.join("a.node"), b"parent t\nnumber 0\n").unwrap();
    assert_eq!(tree_error(tree.usage().unwrap_err()), TreeError::Damaged);
    assert_eq!(
        tree_error(tree.discard("t").unwrap_err()),
        TreeError::Damaged
    );
    fs::write(layers.join("tree"), b"what\n").unwrap();
    assert_eq!(tree_error(tree.trunk().unwrap_err()), TreeError::Damaged);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}
