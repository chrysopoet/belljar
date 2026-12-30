//! The changeset between two images (ADR 3tun): over a line of several refreshes it is the
//! difference of the two folders; a path removed and made again in between, under a new number, is
//! one change; images of two unrelated folders give their difference too; a folder whose digest is
//! the same in both is not read.

use belljar_image::build::{Previous, Refresh, refresh_with};
use belljar_image::layer::Change;
use belljar_image::{Image, Kind, diff};
use belljar_testkit::image::{Cases, FakeTree, MemSink, Node, image_of};

/// A change as the tests compare it: the path, the kind it has after (`f`, `d`, `l`, `p` for a
/// FIFO, `s` for a socket's node, or `-` when removed), its mode, and its size or target.
type Seen = (Vec<u8>, char, u32, Vec<u8>);

fn tag(kind: Kind) -> char {
    match kind {
        Kind::File => 'f',
        Kind::Folder => 'd',
        Kind::Symlink => 'l',
        Kind::Fifo => 'p',
        Kind::Socket => 's',
    }
}

fn seen(p: &[u8], c: Change<'_>) -> Seen {
    match c {
        Change::Removed => (p.to_vec(), '-', 0, Vec::new()),
        Change::Folder { mode, .. } => (p.to_vec(), 'd', mode, Vec::new()),
        Change::File { mode, size, .. } => (p.to_vec(), 'f', mode, size.to_le_bytes().to_vec()),
        Change::Symlink { target, .. } => (p.to_vec(), 'l', 0o777, target.to_vec()),
        Change::Node { kind, mode, .. } => (p.to_vec(), tag(kind), mode, Vec::new()),
    }
}

/// The changes from `before` to `after`, sorted, after checking that each path is given once.
fn diffed(before: &Image<'_>, after: &Image<'_>) -> Vec<Seen> {
    let mut out: Vec<Seen> = Vec::new();
    diff(before, after, &mut |p, c| out.push(seen(p, c))).unwrap();
    out.sort();
    for pair in out.windows(2) {
        assert_ne!(pair[0].0, pair[1].0, "a path given twice");
    }
    out
}

/// What changed from one folder to the other, from their nodes: the answer the diff must give.
fn expected(before: &FakeTree, after: &FakeTree) -> Vec<Seen> {
    let node = |n: &Node| -> Option<(Kind, u32, Vec<u8>)> {
        match n {
            Node::File(b, m) => Some((Kind::File, *m, b.clone())),
            Node::Folder(m) => Some((Kind::Folder, *m, Vec::new())),
            Node::Symlink(t) => Some((Kind::Symlink, 0o777, t.clone())),
            Node::Fifo(m) => Some((Kind::Fifo, *m, Vec::new())),
            Node::Socket(m) => Some((Kind::Socket, *m, Vec::new())),
            Node::Other => None,
        }
    };
    let mut out = Vec::new();
    for (p, n) in after.nodes() {
        let Some(now) = node(n) else { continue };
        let was = before.nodes().get(p).and_then(node);
        if was.as_ref() == Some(&now) {
            continue;
        }
        let detail = match now.0 {
            Kind::File => (now.2.len() as u64).to_le_bytes().to_vec(),
            Kind::Folder | Kind::Fifo | Kind::Socket => Vec::new(),
            Kind::Symlink => now.2.clone(),
        };
        out.push((p.clone(), tag(now.0), now.1, detail));
    }
    for (p, n) in before.nodes() {
        if node(n).is_some() && after.nodes().get(p).and_then(node).is_none() {
            out.push((p.clone(), '-', 0, Vec::new()));
        }
    }
    out.sort();
    out
}

/// Changes a generated folder in place: files rewritten or given a new mode, paths removed (a
/// folder with everything under it), made again, or turned into another kind.
fn mutate(cases: &mut Cases, tree: &mut FakeTree) {
    for _ in 0..1 + cases.below(8) {
        let paths: Vec<Vec<u8>> = tree.nodes().keys().cloned().collect();
        if paths.is_empty() {
            return;
        }
        let p = paths[cases.below(paths.len() as u64) as usize].clone();
        match cases.below(6) {
            0 => {
                tree.remove(&p);
            }
            1 => {
                let c = cases.content();
                tree.remove(&p).file(&p, &c);
            }
            2 => {
                tree.remove(&p).folder(&p);
            }
            3 => {
                let t = cases.name();
                tree.remove(&p).symlink(&p, &t);
            }
            4 => {
                tree.set_mode(&p, 0o600 + cases.below(0o177) as u32);
            }
            _ => {
                let mut q = p.clone();
                q.extend(cases.name());
                let c = cases.content();
                tree.file(&q, &c);
            }
        }
    }
}

/// An image refreshed from `previous`, opened on its base.
fn refreshed(previous: &Image<'_>, tree: &FakeTree) -> Vec<u8> {
    let sink = MemSink::new();
    let previous = Previous {
        image: previous,
        written: (0, 0),
    };
    match refresh_with(previous, tree, &sink, 1).unwrap() {
        Refresh::Made(_) => sink.into_bytes(),
        Refresh::Unchanged => panic!("a mutated tree with new change times always differs"),
    }
}

/// Over a line of three refreshes, the diff of the first and the last image is the difference of
/// their folders, whatever was removed and made again in between; a snapshot of the last folder,
/// which is not of the line, gives the same answer, and the diff backwards is the difference the
/// other way.
#[test]
fn the_diff_of_a_line_is_the_difference_of_its_folders() {
    let mut node_changes = 0;
    for seed in 0..100 {
        let mut cases = Cases::new(seed);
        let first_tree = cases.tree(30);
        let first = image_of(&first_tree, 1);
        let first_image = Image::open(&first).unwrap();
        let mut tree = first_tree.clone();
        let mut images: Vec<Vec<u8>> = vec![first.clone()];
        for _ in 0..3 {
            mutate(&mut cases, &mut tree);
            tree.file(b"stamp", &cases.number().to_le_bytes());
            let last = images.last().unwrap();
            let last_image = open_line(&images, last);
            let next = refreshed(&last_image, &tree);
            images.push(next);
        }
        let last = images.last().unwrap();
        let last_image = open_line(&images, last);
        let want = expected(&first_tree, &tree);
        node_changes += want.iter().filter(|c| c.1 == 'p' || c.1 == 's').count();
        assert_eq!(
            diffed(&first_image, &last_image),
            want,
            "seed {seed}: the line"
        );

        let fresh = image_of(&tree, 1);
        let fresh_image = Image::open(&fresh).unwrap();
        assert_eq!(
            diffed(&first_image, &fresh_image),
            want,
            "seed {seed}: a snapshot"
        );

        let back = expected(&tree, &first_tree);
        assert_eq!(
            diffed(&last_image, &first_image),
            back,
            "seed {seed}: backwards"
        );
    }
    assert!(node_changes > 0, "the diffs hold nodes");
}

/// Opens one image of a line on the image it names as its base, found among `images`.
fn open_line<'a>(images: &'a [Vec<u8>], bytes: &'a [u8]) -> Image<'a> {
    let Err(belljar_image::Error::NeedsBase { digest }) = Image::open(bytes) else {
        return Image::open(bytes).unwrap();
    };
    let base = images
        .iter()
        .map(|b| Image::open(b))
        .find_map(|i| i.ok().filter(|i| i.digest() == digest))
        .expect("the base is in the line");
    Image::open_on(bytes, &base).unwrap()
}

/// A path removed in one refresh and made again in the next takes a new number; the diff of the
/// first and the last image gives it once, as changed or not at all, never as removed and new.
#[test]
fn a_path_made_again_under_a_new_number_is_one_change() {
    let mut tree = FakeTree::new();
    tree.file(b"same.txt", b"one")
        .file(b"edited.txt", b"one")
        .file(b"kind", b"file");
    let a = image_of(&tree, 1);
    let a_image = Image::open(&a).unwrap();
    tree.remove(b"same.txt")
        .remove(b"edited.txt")
        .remove(b"kind");
    let b = refreshed(&a_image, &tree);
    let b_image = Image::open_on(&b, &a_image).unwrap();
    tree.file(b"same.txt", b"one")
        .file(b"edited.txt", b"two")
        .folder(b"kind");
    let c = refreshed(&b_image, &tree);
    let line = [a.clone(), b.clone()];
    let c_image = open_line(&line, &c);
    let numbers = |i: &Image<'_>, p: &[u8]| i.find(p).unwrap().unwrap().number();
    assert_ne!(
        numbers(&a_image, b"same.txt"),
        numbers(&c_image, b"same.txt")
    );
    assert_eq!(
        diffed(&a_image, &c_image),
        vec![
            (
                b"edited.txt".to_vec(),
                'f',
                0o644,
                3u64.to_le_bytes().to_vec()
            ),
            (b"kind".to_vec(), 'd', 0o755, Vec::new()),
        ]
    );
}

/// Two images of the same content have no change, whatever their times, and an image has none
/// against itself.
#[test]
fn the_same_content_is_no_change() {
    let mut cases = Cases::new(7);
    let tree = cases.tree(50);
    let a = image_of(&tree, 1);
    let a_image = Image::open(&a).unwrap();
    assert_eq!(diffed(&a_image, &a_image), Vec::new());
    let mut touched = tree.clone();
    touched.modified = (1_900_000_000, 5);
    let b = image_of(&touched, 3);
    let b_image = Image::open(&b).unwrap();
    assert_eq!(
        diffed(&a_image, &b_image),
        Vec::new(),
        "times are not a change"
    );
}

/// Two unrelated folders' images give the difference of the folders.
#[test]
fn images_of_two_folders_give_their_difference() {
    let mut a = FakeTree::new();
    a.file(b"a.txt", b"a")
        .file(b"b.txt", b"b")
        .file(b"d/x", b"x");
    let mut b = FakeTree::new();
    b.file(b"b.txt", b"b")
        .file(b"c.txt", b"c")
        .file(b"d", b"now a file");
    let ai = image_of(&a, 1);
    let bi = image_of(&b, 1);
    let got = diffed(&Image::open(&ai).unwrap(), &Image::open(&bi).unwrap());
    assert_eq!(got, expected(&a, &b));
}

/// A folder whose digest is the same in both images is not entered: the rows under it in the
/// later image are made unreadable, and the diff still gives the one change made elsewhere.
#[test]
fn a_folder_with_the_same_digest_is_not_read() {
    let mut tree = FakeTree::new();
    for i in 0..50 {
        tree.file(format!("big/{i:02}.txt").as_bytes(), b"same");
    }
    tree.file(b"small/x", b"one");
    let a = image_of(&tree, 1);
    tree.file(b"small/x", b"two");
    let mut b = image_of(&tree, 1);
    let rows: Vec<u64> = {
        let image = Image::open(&b).unwrap();
        let big = image.find(b"big").unwrap().unwrap();
        let layout = image.layout();
        image
            .list(&big)
            .unwrap()
            .map(|e| {
                let at = (layout.numbers_off + 4 * u64::from(e.unwrap().number())) as usize;
                u64::from(u32::from_le_bytes(b[at..at + 4].try_into().unwrap()))
            })
            .collect()
    };
    let entries_off = Image::open(&b).unwrap().layout().entries_off;
    for row in rows {
        // The kind byte, at offset 4 of a 64-byte row, set to a kind no entry has.
        b[(entries_off + row * 64 + 4) as usize] = 0xee;
    }
    let damaged = Image::open(&b).unwrap();
    assert!(damaged.verify().is_err(), "the rows are unreadable");
    assert_eq!(
        diffed(&Image::open(&a).unwrap(), &damaged),
        vec![(b"small/x".to_vec(), 'f', 0o644, 3u64.to_le_bytes().to_vec())]
    );
}
