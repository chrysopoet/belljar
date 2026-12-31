//! Path resolution within one image, against a model that resolves the same paths over the
//! testkit's tree, and the read set's record of what a resolution found and missed.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicU64;

use poet_vm_image::{Image, Last, ReadSet, Stop, miss_hash, resolve};
use poet_vm_testkit::image::{Cases, FakeTree, Node, image_of};

#[test]
fn repeated_concurrent_misses_use_one_slot_per_hash() {
    let room = [const { AtomicU64::new(0) }; 3];
    let reads = ReadSet::distinct(&[], &room);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..1024 {
                    for name in [b"a", b"b", b"c"] {
                        reads.record_miss(&[name]);
                    }
                }
            });
        }
    });
    let mut actual: Vec<_> = reads.misses().collect();
    let mut expected = [b"a", b"b", b"c"].map(|name| miss_hash(&[name]));
    actual.sort_unstable();
    expected.sort_unstable();
    assert_eq!(actual, expected);
    assert_eq!(reads.miss_count(), 8 * 1024 * 3);
    assert!(!reads.is_incomplete());
    reads.record_miss(&[b"d"]);
    assert_eq!(reads.miss_count(), 8 * 1024 * 3 + 1);
    assert!(reads.is_incomplete());
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Found(Vec<u8>),
    NotFound,
    NotAFolder,
    Loop,
    Leaves(Vec<u8>),
    AboveRoot,
}

/// The model: Linux's rules over a map of paths, with allocation and no cleverness.
fn model(nodes: &BTreeMap<Vec<u8>, Node>, from: &[u8], path: &[u8], follow_last: bool) -> Outcome {
    let mut cur: Vec<Vec<u8>> = if path.starts_with(b"/") || from.is_empty() {
        vec![]
    } else {
        from.split(|&b| b == b'/').map(|c| c.to_vec()).collect()
    };
    let mut todo: Vec<Vec<u8>> = path
        .split(|&b| b == b'/')
        .filter(|c| !c.is_empty())
        .map(|c| c.to_vec())
        .rev()
        .collect();
    let mut links = 0;
    let get = |c: &[Vec<u8>]| -> Option<&Node> {
        if c.is_empty() {
            Some(&Node::Folder(0o755))
        } else {
            nodes.get(&c.join(&b'/'))
        }
    };
    while let Some(name) = todo.pop() {
        if !matches!(get(&cur), Some(Node::Folder(_))) {
            return Outcome::NotAFolder;
        }
        if name == b"." {
            continue;
        }
        if name == b".." {
            if cur.is_empty() {
                return Outcome::AboveRoot;
            }
            cur.pop();
            continue;
        }
        let mut next = cur.clone();
        next.push(name);
        match get(&next) {
            None | Some(Node::Other) => return Outcome::NotFound,
            Some(Node::Symlink(t)) if !(todo.is_empty() && !follow_last) => {
                links += 1;
                if links > 40 {
                    return Outcome::Loop;
                }
                if t.starts_with(b"/") {
                    return Outcome::Leaves(t.clone());
                }
                for c in t.split(|&b| b == b'/').filter(|c| !c.is_empty()).rev() {
                    todo.push(c.to_vec());
                }
            }
            Some(_) => cur = next,
        }
    }
    Outcome::Found(cur.join(&b'/'))
}

fn carboy_outcome(image: &Image<'_>, from: &[u8], path: &[u8], follow_last: bool) -> Outcome {
    let start = image.find(from).unwrap().unwrap().number();
    let last = if follow_last {
        Last::Follow
    } else {
        Last::NoFollow
    };
    match resolve(image, start, path, last, None) {
        Ok(e) => Outcome::Found(e.path().to_vec()),
        Err(Stop::NotFound { .. }) => Outcome::NotFound,
        Err(Stop::NotAFolder { .. }) => Outcome::NotAFolder,
        Err(Stop::Loop) => Outcome::Loop,
        Err(Stop::Leaves { target, .. }) => Outcome::Leaves(target.to_vec()),
        Err(Stop::AboveRoot) => Outcome::AboveRoot,
        Err(Stop::Damaged(e)) => panic!("damaged: {e}"),
    }
}

#[test]
fn resolution_matches_the_model_for_generated_trees_and_paths() {
    let mut cases = Cases::new(3);
    for _ in 0..150 {
        let tree = cases.tree(80);
        let bytes = image_of(&tree, 2);
        let image = Image::open(&bytes).unwrap();
        let paths: Vec<&Vec<u8>> = tree.nodes().keys().collect();
        let folders: Vec<&Vec<u8>> = tree
            .nodes()
            .iter()
            .filter(|(_, n)| matches!(n, Node::Folder(_)))
            .map(|(p, _)| p)
            .collect();
        for _ in 0..60 {
            let from: Vec<u8> = if folders.is_empty() || cases.below(3) == 0 {
                Vec::new()
            } else {
                folders[cases.below(folders.len() as u64) as usize].clone()
            };
            let mut path = Vec::new();
            if cases.below(5) == 0 {
                path.push(b'/');
            }
            for i in 0..1 + cases.below(4) {
                if i > 0 {
                    path.extend_from_slice(if cases.below(6) == 0 { b"//" } else { b"/" });
                }
                match cases.below(8) {
                    0 => path.extend_from_slice(b"."),
                    1 => path.extend_from_slice(b".."),
                    2 => path.extend(cases.name()),
                    _ if !paths.is_empty() => {
                        let p = paths[cases.below(paths.len() as u64) as usize];
                        let name = p.rsplit(|&b| b == b'/').next().unwrap();
                        path.extend_from_slice(name);
                    }
                    _ => path.extend_from_slice(b"x"),
                }
            }
            let follow = cases.below(2) == 0;
            assert_eq!(
                carboy_outcome(&image, &from, &path, follow),
                model(tree.nodes(), &from, &path, follow),
                "from {:?} path {:?}",
                String::from_utf8_lossy(&from),
                String::from_utf8_lossy(&path)
            );
        }
    }
}

#[test]
fn links_loop_leave_and_are_kept_when_asked() {
    let mut t = FakeTree::new();
    t.symlink(b"a", b"b")
        .symlink(b"b", b"a")
        .symlink(b"out", b"/usr/lib")
        .symlink(b"d/up", b"../f")
        .file(b"f", b"x");
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let root = image.root().unwrap().number();
    assert!(matches!(
        resolve(&image, root, b"a", Last::Follow, None),
        Err(Stop::Loop)
    ));
    match resolve(&image, root, b"out/libc.so", Last::Follow, None) {
        Err(Stop::Leaves { target, .. }) => assert_eq!(target, b"/usr/lib"),
        other => panic!("{:?}", other.map(|e| e.path().to_vec())),
    }
    let kept = resolve(&image, root, b"d/up", Last::NoFollow, None)
        .ok()
        .unwrap();
    assert_eq!(kept.path(), b"d/up");
    let followed = resolve(&image, root, b"d/up", Last::Follow, None)
        .ok()
        .unwrap();
    assert_eq!(followed.path(), b"f");
    assert!(matches!(
        resolve(&image, root, b"f/x", Last::Follow, None),
        Err(Stop::NotAFolder { .. })
    ));
    assert!(matches!(
        resolve(&image, root, b"..", Last::Follow, None),
        Err(Stop::AboveRoot)
    ));
}

/// Every lookup that finds nothing is in the read set, as the hash of its normalised path.
#[test]
fn every_miss_is_recorded_and_a_full_buffer_marks_the_set_incomplete() {
    let mut cases = Cases::new(11);
    let tree = cases.tree(120);
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()))
        .map(|_| AtomicU64::new(0))
        .collect();
    let room: Vec<AtomicU64> = (0..64).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &room);
    let root = image.root().unwrap().number();
    let mut expected = Vec::new();
    for i in 0..64 {
        let name = format!("missing-{i}");
        let path = name.as_bytes();
        assert!(matches!(
            resolve(&image, root, path, Last::Follow, Some(&reads)),
            Err(Stop::NotFound { .. })
        ));
        expected.push(miss_hash(&[path]));
    }
    assert_eq!(reads.misses().collect::<Vec<_>>(), expected);
    assert_eq!(reads.miss_count(), 64);
    assert!(!reads.is_incomplete());
    let _ = resolve(&image, root, b"one-more", Last::Follow, Some(&reads));
    assert!(
        reads.is_incomplete(),
        "never short: a full buffer marks the set incomplete"
    );
    // The hash of a miss in a folder is the hash of its whole path.
    let mut t = FakeTree::new();
    t.folder(b"src");
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let room: Vec<AtomicU64> = (0..1).map(|_| AtomicU64::new(0)).collect();
    let bits: Vec<AtomicU64> = (0..1).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &room);
    let root = image.root().unwrap().number();
    let _ = resolve(&image, root, b"./src//lib.rs", Last::Follow, Some(&reads));
    assert_eq!(
        reads.misses().collect::<Vec<_>>(),
        vec![miss_hash(&[b"src/lib.rs"])]
    );
    let src = image.find(b"src").unwrap().unwrap();
    assert!(reads.contains(src.number()));
}

/// A path of one name, answered with one search of the folder (ADR w5ne), gives what the general
/// resolution gives: a file, a folder, a symlink followed or kept, a miss recorded under the
/// folder's path, and a refusal from a file.
#[test]
fn a_single_name_resolves_as_the_general_path_does() {
    let mut t = FakeTree::new();
    t.file(b"d/f", b"x")
        .folder(b"d/sub")
        .symlink(b"d/link", b"f")
        .symlink(b"d/far", b"/etc/x")
        .file(b"d/.hidden", b"h");
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let d = image.find(b"d").unwrap().unwrap().number();
    let f = image.find(b"d/f").unwrap().unwrap().number();
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()))
        .map(|_| AtomicU64::new(0))
        .collect();
    let room: Vec<AtomicU64> = (0..8).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &room);
    let path = |name: &[u8], last| {
        resolve(&image, d, name, last, Some(&reads))
            .ok()
            .map(|e| e.path().to_vec())
    };
    assert_eq!(path(b"f", Last::Follow), Some(b"d/f".to_vec()));
    assert!(reads.contains(f), "the lookup is in the read set");
    assert_eq!(path(b"sub", Last::Follow), Some(b"d/sub".to_vec()));
    assert_eq!(path(b"link", Last::Follow), Some(b"d/f".to_vec()));
    assert_eq!(path(b"link", Last::NoFollow), Some(b"d/link".to_vec()));
    assert_eq!(path(b".hidden", Last::Follow), Some(b"d/.hidden".to_vec()));
    assert!(matches!(
        resolve(&image, d, b"far", Last::Follow, None),
        Err(Stop::Leaves {
            target: b"/etc/x",
            ..
        })
    ));
    assert!(matches!(
        resolve(&image, d, b"nothing", Last::Follow, Some(&reads)),
        Err(Stop::NotFound { folder }) if folder == d
    ));
    assert_eq!(
        reads.misses().collect::<Vec<_>>(),
        vec![miss_hash(&[b"d/nothing"])],
        "a miss is recorded under the folder's path"
    );
    assert!(matches!(
        resolve(&image, f, b"x", Last::Follow, None),
        Err(Stop::NotAFolder { .. })
    ));
}

/// A path borrowed for less time than the image still gives the image's entry: a reader resolves
/// a path it holds only for the call, and keeps the entry.
#[test]
fn the_entry_outlives_the_path_it_was_found_with() {
    let mut t = FakeTree::new();
    t.file(b"a/b", b"x");
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let root = image.root().unwrap().number();
    let entry = {
        let path = b"a/b".to_vec();
        resolve(&image, root, &path, Last::Follow, None)
            .ok()
            .unwrap()
    };
    assert_eq!(image.content(&entry).unwrap(), b"x");
}

/// Skipping children with `nth` gives the entry that as many `next` calls give.
#[test]
fn skipping_children_gives_the_same_entry_as_reading_them() {
    let mut t = FakeTree::new();
    for i in 0..20 {
        t.file(format!("d/f{i:02}").as_bytes(), b"x");
    }
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let d = image.find(b"d").unwrap().unwrap();
    for n in 0..22 {
        let mut by_next = image.list(&d).unwrap();
        for _ in 0..n {
            by_next.next();
        }
        let a = by_next.next().map(|e| e.unwrap().path().to_vec());
        let b = image
            .list(&d)
            .unwrap()
            .nth(n)
            .map(|e| e.unwrap().path().to_vec());
        assert_eq!(a, b, "child {n}");
        let mut rest = image.list(&d).unwrap();
        rest.nth(n);
        assert_eq!(
            rest.count(),
            20usize.saturating_sub(n + 1),
            "what is left after {n}"
        );
    }
}
