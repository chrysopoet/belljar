//! Refresh by walk (ADR k7qa): a refresh gives the image a new snapshot gives, keeps every path's
//! entry number, reads only what changed, and keeps unchanged bytes in a base.

use std::collections::BTreeMap;

use poet_vm_image::build::{Previous, Refresh, Snapshot, refresh_with, snapshot_with};
use poet_vm_image::{Image, Kind};
use poet_vm_testkit::image::{Cases, FakeTree, MemSink, Node};

const LONG_AGO: (i64, u32) = (1_000_000, 0);
const WRITTEN: (i64, u32) = (2_000_000, 0);

/// An image file of a line: its bytes, and the bytes of its base if it has one.
struct Held {
    bytes: Vec<u8>,
    base: Option<Vec<u8>>,
}

impl Held {
    fn with<R>(&self, f: impl FnOnce(&Image<'_>) -> R) -> R {
        match &self.base {
            None => f(&Image::open(&self.bytes).unwrap()),
            Some(b) => {
                let base = Image::open(b).unwrap();
                f(&Image::open_on(&self.bytes, &base).unwrap())
            }
        }
    }
}

fn snap(tree: &FakeTree) -> (Snapshot, Held) {
    let sink = MemSink::new();
    let made = snapshot_with(tree, &sink, 2).unwrap();
    (
        made,
        Held {
            bytes: sink.into_bytes(),
            base: None,
        },
    )
}

/// Refreshes `held` from `tree`, and returns the new image with the base it needs.
fn refresh(held: &Held, tree: &FakeTree) -> (Refresh, Option<Held>) {
    let sink = MemSink::new();
    let done = held.with(|img| {
        refresh_with(
            Previous {
                image: img,
                written: WRITTEN,
            },
            tree,
            &sink,
            3,
        )
        .unwrap()
    });
    let Refresh::Made(made) = &done else {
        return (done, None);
    };
    let base = made.base.map(|d| {
        // The base is the previous image, or the previous image's base.
        if held.with(|i| i.digest()) == d && held.with(|i| i.base().is_none()) {
            held.bytes.clone()
        } else {
            held.base.clone().expect("the previous base")
        }
    });
    let new = Held {
        bytes: sink.into_bytes(),
        base,
    };
    (done, Some(new))
}

fn numbers(held: &Held) -> BTreeMap<Vec<u8>, u32> {
    held.with(|img| {
        (0..img.number_space())
            .filter_map(|n| img.entry(n).ok())
            .map(|e| (e.path().to_vec(), e.number()))
            .collect()
    })
}

fn contents(held: &Held) -> BTreeMap<Vec<u8>, Vec<u8>> {
    held.with(|img| {
        (0..img.number_space())
            .filter_map(|n| img.entry(n).ok())
            .filter(|e| e.kind() == Kind::File)
            .map(|e| (e.path().to_vec(), img.content(&e).unwrap().to_vec()))
            .collect()
    })
}

fn sample() -> FakeTree {
    let mut t = FakeTree::new();
    t.modified = LONG_AGO;
    t.file(b"a.txt", b"alpha")
        .file(b"src/main.rs", b"fn main() {}\n")
        .file(b"src/big.bin", &vec![7u8; 40_000])
        .symlink(b"link", b"src/main.rs");
    t
}

#[test]
fn nothing_changed_writes_nothing() {
    let tree = sample();
    let (_, held) = snap(&tree);
    let (done, _) = refresh(&held, &tree);
    assert_eq!(done, Refresh::Unchanged);
}

#[test]
fn one_change_is_read_alone_and_the_rest_stays_in_the_base() {
    let mut tree = sample();
    for i in 0..100 {
        tree.file(format!("many/{i}.txt").as_bytes(), &vec![b'x'; 1000]);
    }
    let (first, held) = snap(&tree);
    tree.file(b"a.txt", b"ALPHA");
    let (done, new) = refresh(&held, &tree);
    let Refresh::Made(made) = done else {
        panic!("changed")
    };
    let new = new.unwrap();
    assert_eq!(made.files_read, 1);
    assert_eq!(made.base, Some(first.digest));
    assert!(made.len < first.len, "the delta holds only what changed");
    assert_eq!(made.digest, snap(&tree).0.digest);
    assert_eq!(numbers(&new), numbers(&held));
    assert_eq!(contents(&new)[&b"a.txt"[..]], b"ALPHA");
    new.with(|img| img.verify().unwrap());
}

#[test]
fn a_same_size_rewrite_is_seen_by_its_change_time() {
    let mut tree = sample();
    let (_, held) = snap(&tree);
    tree.file(b"a.txt", b"ALPHA");
    let (done, _) = refresh(&held, &tree);
    assert!(matches!(done, Refresh::Made(m) if m.files_read == 1));
}

/// ADR k7qa, as it was amended: a file modified just before the image
/// was written is read again, and is unchanged when its bytes give the same digest.
#[test]
fn a_file_modified_just_before_the_image_was_written_is_read_again() {
    let mut tree = sample();
    tree.modified = (WRITTEN.0 - 1, 0);
    let (_, held) = snap(&tree);
    let (done, _) = refresh(&held, &tree);
    assert_eq!(
        done,
        Refresh::Unchanged,
        "every racy file read again is equal"
    );
    // A change in the same tick: the same size, times and inode, other bytes.
    let a = tree.nodes()[&b"a.txt"[..]].clone();
    let Node::File(bytes, _) = a else { panic!() };
    let mut other = bytes.clone();
    other[0] ^= 0x20;
    tree.rewrite_unseen(b"a.txt", &other);
    let (done, new) = refresh(&held, &tree);
    let Refresh::Made(made) = done else {
        panic!("a racy file with other bytes makes an image")
    };
    assert_eq!(made.digest, snap(&tree).0.digest);
    assert_eq!(contents(&new.unwrap())[&b"a.txt"[..]], other);
}

#[test]
fn a_new_path_takes_a_number_never_used_and_a_removed_one_is_not_reused() {
    let mut tree = sample();
    let (_, held) = snap(&tree);
    let space = held.with(|i| i.number_space());
    tree.remove(b"a.txt");
    let (_, second) = refresh(&held, &tree);
    let second = second.unwrap();
    tree.file(b"a.txt", b"back");
    let (_, third) = refresh(&second, &tree);
    let third = third.unwrap();
    let n = numbers(&third)[&b"a.txt"[..]];
    assert!(
        n >= space,
        "a removed number is not given again: {n} < {space}"
    );
}

#[test]
fn many_changes_merge_into_a_whole_image() {
    let mut tree = sample();
    let (_, held) = snap(&tree);
    tree.file(b"src/big.bin", &vec![8u8; 40_000]);
    let (done, new) = refresh(&held, &tree);
    let Refresh::Made(made) = done else { panic!() };
    assert_eq!(made.base, None, "most bytes changed: a whole image");
    assert_eq!(new.unwrap().base, None);
}

#[test]
fn a_chain_keeps_one_base() {
    let mut tree = sample();
    for i in 0..100 {
        tree.file(format!("many/{i}.txt").as_bytes(), &vec![b'x'; 1000]);
    }
    let (first, mut held) = snap(&tree);
    for i in 0..5 {
        tree.file(format!("many/{i}.txt").as_bytes(), &vec![b'y'; 1000]);
        let (done, new) = refresh(&held, &tree);
        let Refresh::Made(made) = done else { panic!() };
        assert_eq!(
            made.base,
            Some(first.digest),
            "refresh {i} uses the first image"
        );
        held = new.unwrap();
        assert_eq!(contents(&held), contents(&snap(&tree).1));
    }
}

/// The property: whatever changes, a refresh's image equals a new snapshot's in digest and
/// content, and every path that stays keeps its number.
#[test]
fn a_refresh_equals_a_new_snapshot() {
    let mut cases = Cases::new(77);
    for _ in 0..60 {
        let mut tree = cases.tree(80);
        tree.modified = LONG_AGO;
        let (_, mut held) = snap(&tree);
        for _ in 0..4 {
            let paths: Vec<Vec<u8>> = tree.nodes().keys().cloned().collect();
            for _ in 0..cases.below(6) {
                let p = &paths[cases.below(paths.len() as u64) as usize];
                match (cases.below(3), tree.nodes().get(p)) {
                    (0, Some(Node::File(..))) => {
                        let c = cases.content();
                        tree.file(p, &c);
                    }
                    (1, Some(_)) => {
                        tree.remove(p);
                    }
                    _ => {
                        let mut q = p.clone();
                        q.extend_from_slice(b".new");
                        if !tree.nodes().contains_key(&q) {
                            let c = cases.content();
                            tree.file(&q, &c);
                        }
                    }
                }
            }
            let before = numbers(&held);
            let (fresh, fresh_held) = snap(&tree);
            match refresh(&held, &tree) {
                (Refresh::Unchanged, _) => {
                    assert_eq!(held.with(|i| i.digest()), fresh.digest);
                }
                (Refresh::Made(made), Some(new)) => {
                    assert_eq!(made.digest, fresh.digest);
                    new.with(|i| i.verify().unwrap());
                    assert_eq!(contents(&new), contents(&fresh_held));
                    for (path, n) in numbers(&new) {
                        if let Some(old) = before.get(&path) {
                            assert_eq!(
                                *old,
                                n,
                                "{:?} kept its number",
                                String::from_utf8_lossy(&path)
                            );
                        }
                    }
                    held = new;
                }
                _ => unreachable!(),
            }
        }
    }
}
