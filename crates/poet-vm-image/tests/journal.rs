//! Refresh from a journal (ADR k7qa): with the fake journal's events, merges, drops and losses,
//! a hinted refresh gives the image a new snapshot gives, and lists only what the hint leaves
//! untrusted.

use std::sync::atomic::{AtomicUsize, Ordering};

use poet_vm_image::Image;
use poet_vm_image::build::{
    Previous, Refresh, Source, SourceEntry, SourceError, SourceFile, refresh_hinted, snapshot_with,
};
use poet_vm_image::journal::{Hint, Journal, WalkReason};
use poet_vm_testkit::image::{Cases, FakeJournal, FakeTree, MemSink, Node, check_journal};

const LONG_AGO: (i64, u32) = (1_000_000, 0);
const WRITTEN: (i64, u32) = (2_000_000, 0);

/// A source that counts the folders it lists.
struct Counting<'a> {
    inner: &'a FakeTree,
    lists: AtomicUsize,
}

impl Source for Counting<'_> {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        self.lists.fetch_add(1, Ordering::Relaxed);
        self.inner.list(path)
    }
    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        self.inner.open(path)
    }
    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        self.inner.read_link(path)
    }
}

fn snap(tree: &FakeTree) -> ([u8; 32], Vec<u8>) {
    let sink = MemSink::new();
    let made = snapshot_with(tree, &sink, 2).unwrap();
    (made.digest, sink.into_bytes())
}

fn parent(path: &[u8]) -> Vec<u8> {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => path[..i].to_vec(),
        None => Vec::new(),
    }
}

/// Refreshes the whole image `bytes` (no base) with `hint`; the new image is opened on it.
fn hinted(bytes: &[u8], tree: &FakeTree, hint: &Hint) -> (Refresh, Option<Vec<u8>>, usize) {
    let old = Image::open(bytes).unwrap();
    let sink = MemSink::new();
    let source = Counting {
        inner: tree,
        lists: AtomicUsize::new(0),
    };
    let done = refresh_hinted(
        Previous {
            image: &old,
            written: WRITTEN,
        },
        hint,
        &source,
        &sink,
        2,
    )
    .unwrap();
    let lists = source.lists.load(Ordering::Relaxed);
    match &done {
        Refresh::Made(_) => (done, Some(sink.into_bytes()), lists),
        Refresh::Unchanged => (done, None, lists),
    }
}

fn wide_tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.modified = LONG_AGO;
    for d in 0..20 {
        for f in 0..5 {
            t.file(format!("d{d}/f{f}").as_bytes(), b"x");
        }
    }
    t
}

#[test]
fn only_the_dirty_folder_and_its_parent_are_listed() {
    let mut tree = wide_tree();
    let (_, bytes) = snap(&tree);
    let journal = FakeJournal::new();
    let token = journal.now().unwrap();
    tree.file(b"d7/new", b"hello");
    journal.changed(b"d7");
    let hint = journal.changes(&token, u64::MAX);
    let (done, _, lists) = hinted(&bytes, &tree, &hint);
    let Refresh::Made(made) = done else { panic!() };
    assert_eq!(made.digest, snap(&tree).0);
    assert_eq!(lists, 2, "d7 and the root");
}

#[test]
fn a_merged_event_lists_its_subtree() {
    let mut tree = wide_tree();
    tree.file(b"d3/deep/er/x", b"1");
    tree.modified = LONG_AGO;
    let (_, bytes) = snap(&tree);
    let journal = FakeJournal::new();
    let token = journal.now().unwrap();
    tree.file(b"d3/deep/er/x", b"2");
    journal.merged(b"d3");
    let (done, _, lists) = hinted(&bytes, &tree, &journal.changes(&token, u64::MAX));
    assert!(matches!(done, Refresh::Made(m) if m.digest == snap(&tree).0));
    assert_eq!(lists, 4, "the root, d3, d3/deep and d3/deep/er");
}

/// ADR k7qa: a token so far behind that its replay costs more than a walk of the
/// caller's image is walked, with its own reason.
#[test]
fn a_token_far_behind_is_walked_by_cost() {
    use poet_vm_image::journal::{WALK_NS_PER_ENTRY, walk_is_cheaper};
    assert!(
        !walk_is_cheaper(1000, WALK_NS_PER_ENTRY, 1000),
        "equal costs replay"
    );
    assert!(walk_is_cheaper(1001, WALK_NS_PER_ENTRY, 1000));
    assert!(walk_is_cheaper(u64::MAX, u64::MAX, 1), "no overflow");
    assert!(!walk_is_cheaper(300_000_000, 38, u64::MAX));
    // 300,000,000 events at 38 ns against a walk of 100,000 entries: the walk.
    assert!(walk_is_cheaper(300_000_000, 38, 100_000));

    let journal = FakeJournal::new();
    journal.set_replay_cost(38);
    let token = journal.now().unwrap();
    journal.changed(b"d1");
    journal.elsewhere(9_999);
    // 10,000 events at 38 ns is 380 µs: cheaper than walking 2,000 entries, dearer than 1,000.
    assert!(matches!(journal.changes(&token, 2_000), Hint::Folders(_)));
    assert_eq!(
        journal.changes(&token, 1_000),
        Hint::Everything(WalkReason::Behind)
    );
}

#[test]
fn drops_losses_and_failures_walk_everything() {
    let journal = FakeJournal::new();
    let token = journal.now().unwrap();
    journal.drop_events();
    assert_eq!(
        journal.changes(&token, u64::MAX),
        Hint::Everything(WalkReason::Dropped)
    );
    let token = journal.now().unwrap();
    journal.lose();
    assert_eq!(
        journal.changes(&token, u64::MAX),
        Hint::Everything(WalkReason::Rewound)
    );
    journal.set_failing(true);
    assert!(journal.now().is_err());
    assert_eq!(
        journal.changes(&token, u64::MAX),
        Hint::Everything(WalkReason::Unavailable)
    );

    let mut tree = wide_tree();
    let (_, bytes) = snap(&tree);
    tree.file(b"d1/f1", b"changed");
    let (done, _, lists) = hinted(&bytes, &tree, &Hint::Everything(WalkReason::Dropped));
    assert!(matches!(done, Refresh::Made(m) if m.digest == snap(&tree).0));
    assert_eq!(lists, 21);
}

#[test]
fn the_fake_journal_passes_the_journal_contract() {
    let journal = FakeJournal::new();
    check_journal(&journal, &mut |i| {
        let folder = format!("d{i}").into_bytes();
        journal.changed(&folder);
        folder
    });
}

/// The property: whatever changes, when the journal reports each change's folder (sometimes as
/// a merged event on a folder above it), a hinted refresh equals a new snapshot.
#[test]
fn a_hinted_refresh_equals_a_new_snapshot() {
    let mut cases = Cases::new(1234);
    for _ in 0..80 {
        let mut tree = cases.tree(80);
        tree.modified = LONG_AGO;
        let (_, mut bytes) = snap(&tree);
        let journal = FakeJournal::new();
        for _ in 0..3 {
            let token = journal.now().unwrap();
            let paths: Vec<Vec<u8>> = tree.nodes().keys().cloned().collect();
            for _ in 0..cases.below(5) + 1 {
                let p = paths[cases.below(paths.len() as u64) as usize].clone();
                if !tree.nodes().contains_key(&p) {
                    continue;
                }
                match (cases.below(3), tree.nodes().get(&p)) {
                    (0, Some(Node::File(..))) => {
                        let c = cases.content();
                        tree.file(&p, &c);
                    }
                    (1, _) => {
                        tree.remove(&p);
                    }
                    _ => {
                        let mut q = p.clone();
                        q.extend_from_slice(b".new");
                        if tree.nodes().contains_key(&q) {
                            continue;
                        }
                        let c = cases.content();
                        tree.file(&q, &c);
                    }
                }
                let folder = parent(&p);
                if cases.below(4) == 0 {
                    journal.merged(&parent(&folder));
                } else {
                    journal.changed(&folder);
                }
            }
            let hint = journal.changes(&token, u64::MAX);
            let (fresh, _) = snap(&tree);
            match hinted(&bytes, &tree, &hint) {
                (Refresh::Made(m), Some(new), _) => {
                    assert_eq!(m.digest, fresh, "hint {hint:?}");
                    // Keep the line whole, so the next refresh opens without a base.
                    let merged = Image::open(&new).is_ok();
                    bytes = if merged { new } else { snap(&tree).1 };
                }
                (Refresh::Unchanged, _, _) => {
                    assert_eq!(Image::open(&bytes).unwrap().digest(), fresh);
                }
                _ => unreachable!(),
            }
        }
    }
}

/// Regression: a file removed before the journal recorded it is in a folder the hint trusts; when
/// the refresh reads it (the racy rule), the source contradicts the hint, and the refresh walks
/// instead of failing.
#[test]
fn a_hint_the_source_contradicts_falls_back_to_a_walk() {
    let mut tree = wide_tree();
    // Recent times: every file is racy, so the refresh reads them again.
    tree.modified = (WRITTEN.0 - 1, 0);
    let (_, bytes) = snap(&tree);
    tree.remove(b"d9/f0");
    let (done, _, lists) = hinted(&bytes, &tree, &Hint::Folders(vec![]));
    let Refresh::Made(made) = done else {
        panic!("the removal is found")
    };
    assert_eq!(made.digest, snap(&tree).0);
    assert!(lists > 1, "the refresh walked");
}
