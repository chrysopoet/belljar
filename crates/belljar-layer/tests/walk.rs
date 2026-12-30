//! The walk on the machine: the Source contract, and the bulk listing equal to `read_dir` and
//! `lstat`, entry by entry.

use std::fs;
use std::path::PathBuf;

use belljar_image::build::Source;
use belljar_layer::walk::{DirSource, list_by_stat_for_tests};
use belljar_testkit::image::{Cases, Node, check_source};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("carboy-walk-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn portable_tree(seed: u64) -> belljar_testkit::image::FakeTree {
    let mut tree = Cases::portable(seed).tree(150);
    let drop: Vec<Vec<u8>> = tree
        .nodes()
        .iter()
        .filter(|(_, n)| {
            **n == Node::Other
                || (!cfg!(unix) && matches!(n, Node::Symlink(_) | Node::Fifo(_) | Node::Socket(_)))
        })
        .map(|(p, _)| p.clone())
        .collect();
    for p in drop {
        tree.remove(&p);
    }
    tree
}

#[test]
fn a_folder_passes_the_source_contract() {
    for seed in 0..8 {
        let tree = portable_tree(seed);
        let dir = scratch(&format!("contract-{seed}"));
        tree.write_to(&dir).unwrap();
        check_source(&DirSource::new(&dir), &tree);
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn the_listing_equals_read_dir_and_lstat() {
    let tree = portable_tree(99);
    let dir = scratch("equal");
    tree.write_to(&dir).unwrap();
    let source = DirSource::new(&dir);
    let mut folders = vec![Vec::<u8>::new()];
    folders.extend(
        tree.nodes()
            .iter()
            .filter(|(_, n)| matches!(n, Node::Folder(_)))
            .map(|(p, _)| p.clone()),
    );
    for f in folders {
        let mut got = source.list(&f).unwrap();
        let at = if f.is_empty() {
            dir.clone()
        } else {
            dir.join(String::from_utf8(f.clone()).unwrap())
        };
        let mut want = list_by_stat_for_tests(&at).unwrap();
        got.sort_by(|a, b| a.name.cmp(&b.name));
        want.sort_by(|a, b| a.name.cmp(&b.name));
        // Folder sizes differ by listing and mean nothing to an image.
        for e in got.iter_mut().chain(want.iter_mut()) {
            if e.kind != Some(belljar_image::Kind::File) {
                e.size = 0;
            }
        }
        assert_eq!(got, want, "folder {:?}", String::from_utf8_lossy(&f));
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_folder_is_not_found() {
    let e = DirSource::new("/nonexistent/carboy-walk")
        .list(b"")
        .unwrap_err();
    assert_eq!(e.kind, belljar_image::build::SourceErrorKind::NotFound);
}

/// A FIFO and a socket's node are listed as nodes, with their modes, by the bulk listing and by
/// `lstat` alike, and an image packed from the folder holds them with no data (ADR k7qa).
#[cfg(unix)]
#[test]
fn a_fifo_and_a_socket_are_listed_and_packed_as_nodes() {
    use belljar_image::Kind;
    let dir = scratch("nodes");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"a.txt", b"a").fifo(b"pipe").socket(b"run/sock");
    tree.set_mode(b"pipe", 0o600);
    tree.write_to(&dir).unwrap();
    let source = DirSource::new(&dir);
    let kinds =
        |entries: Vec<belljar_image::build::SourceEntry>| -> Vec<(Vec<u8>, Option<Kind>, u32)> {
            let mut v: Vec<_> = entries
                .into_iter()
                .map(|e| (e.name, e.kind, e.mode))
                .collect();
            v.sort_by(|a, b| a.0.cmp(&b.0));
            v
        };
    assert_eq!(
        kinds(source.list(b"").unwrap()),
        vec![
            (b"a.txt".to_vec(), Some(Kind::File), 0o644),
            (b"pipe".to_vec(), Some(Kind::Fifo), 0o600),
            (b"run".to_vec(), Some(Kind::Folder), 0o755),
        ]
    );
    assert_eq!(
        kinds(source.list(b"run").unwrap()),
        kinds(list_by_stat_for_tests(&dir.join("run")).unwrap())
    );
    assert_eq!(
        kinds(source.list(b"run").unwrap()),
        vec![(b"sock".to_vec(), Some(Kind::Socket), 0o755)]
    );
    let sink = belljar_testkit::image::MemSink::new();
    let made = belljar_image::build::snapshot_with(&source, &sink, 2).unwrap();
    assert!(made.skipped.is_empty());
    let bytes = sink.into_bytes();
    let image = belljar_image::Image::open(&bytes).unwrap();
    image.verify().unwrap();
    let pipe = image.find(b"pipe").unwrap().unwrap();
    assert_eq!(
        (pipe.kind(), pipe.mode(), pipe.size()),
        (Kind::Fifo, 0o600, 0)
    );
    let sock = image.find(b"run/sock").unwrap().unwrap();
    assert_eq!(sock.kind(), Kind::Socket);
    assert!(image.data_range(&sock).is_none());
    let in_memory = belljar_testkit::image::image_of(&tree, 1);
    assert_eq!(
        image.digest(),
        belljar_image::Image::open(&in_memory).unwrap().digest(),
        "the same digest as the tree in memory"
    );
    fs::remove_dir_all(&dir).unwrap();
}
