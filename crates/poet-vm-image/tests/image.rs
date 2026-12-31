//! The image format, through the core with the testkit's fakes: what a snapshot packs reads back
//! exactly, the same folder gives the same bytes, and a failure is an error with its identity.

use std::sync::atomic::AtomicU64;

use poet_vm_image::build::{
    BuildError, SinkErrorKind, SourceErrorKind, digest, digest_with, snapshot_with,
};
use poet_vm_image::{Access, Error, Image, Kind, PAGE, ReadSet};
use poet_vm_testkit::image::{Cases, FakeTree, Fault, MemSink, Node, image_of};

fn sample() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"README.md", b"hello\n")
        .file(b"src/main.rs", b"fn main() {}\n")
        .file(b"src/big.bin", &vec![7u8; 40_000])
        .file(b"src/empty", b"")
        .folder(b"target")
        .symlink(b"link", b"src/main.rs")
        .other(b"pipe");
    t
}

#[test]
fn a_snapshot_reads_back_paths_kinds_and_bytes() {
    let bytes = image_of(&sample(), 4);
    let image = Image::open(&bytes).unwrap();
    image.verify().unwrap();
    let main = image.find(b"src/main.rs").unwrap().unwrap();
    assert_eq!(main.kind(), Kind::File);
    assert_eq!(image.content(&main).unwrap(), b"fn main() {}\n");
    assert_eq!(main.name(), b"main.rs");
    assert_eq!(image.parent(&main).unwrap().path(), b"src");
    let link = image.find(b"link").unwrap().unwrap();
    assert_eq!(image.link_target(&link).unwrap(), b"src/main.rs");
    assert!(image.find(b"pipe").unwrap().is_none());
    assert!(image.find(b"src/nothing").unwrap().is_none());
    let names: Vec<Vec<u8>> = image
        .list(&image.find(b"src").unwrap().unwrap())
        .unwrap()
        .map(|e| e.unwrap().name().to_vec())
        .collect();
    assert_eq!(
        names,
        [b"big.bin".to_vec(), b"empty".to_vec(), b"main.rs".to_vec()]
    );
    assert_eq!(image.root().unwrap().child_count(), 4);
}

#[test]
fn reading_past_the_end_gives_nothing_and_a_folder_has_no_bytes() {
    let bytes = image_of(&sample(), 1);
    let image = Image::open(&bytes).unwrap();
    let readme = image.find(b"README.md").unwrap().unwrap();
    let mut buf = [0u8; 4];
    assert_eq!(image.read_at(&readme, 2, &mut buf).unwrap(), 4);
    assert_eq!(&buf, b"llo\n");
    assert_eq!(image.read_at(&readme, 6, &mut buf).unwrap(), 0);
    assert_eq!(image.read_at(&readme, u64::MAX, &mut buf).unwrap(), 0);
    let src = image.find(b"src").unwrap().unwrap();
    assert_eq!(
        image.read_at(&src, 0, &mut buf),
        Err(Error::NotAFile {
            number: src.number()
        })
    );
    assert!(matches!(image.list(&readme), Err(Error::NotAFolder { .. })));
    assert!(matches!(
        image.link_target(&readme),
        Err(Error::NotASymlink { .. })
    ));
    assert!(matches!(
        image.entry(9999),
        Err(Error::NoSuchEntry { number: 9999 })
    ));
}

#[test]
fn the_same_folder_gives_the_same_bytes_whatever_the_threads() {
    let mut cases = Cases::new(7);
    for _ in 0..20 {
        let tree = cases.tree(300);
        let one = image_of(&tree, 1);
        assert_eq!(image_of(&tree, 1), one);
        assert_eq!(image_of(&tree, 4), one);
        assert_eq!(image_of(&tree, 15), one);
    }
}

#[test]
fn files_of_a_page_or_more_start_on_a_page_and_the_data_region_does() {
    let bytes = image_of(&sample(), 2);
    let image = Image::open(&bytes).unwrap();
    assert_eq!(image.layout().data_off % PAGE, 0);
    let big = image.find(b"src/big.bin").unwrap().unwrap();
    let (_, off, len) = image.data_range(&big).unwrap();
    assert_eq!(off % PAGE, 0);
    assert_eq!(len, 40_000);
}

/// After a file of a page or more, the next file starts on a 4 KiB boundary, so the rest of the
/// large file's last 4 KiB is zero, as a Linux mapping of it shows (ADR k7qa).
#[test]
fn the_rest_of_a_large_files_last_4_kib_is_zero() {
    let mut t = FakeTree::new();
    t.folder(b"a");
    t.file(b"a/big.bin", &[0xab; 40_000]);
    t.file(b"a/c.txt", &[0xff; 100]);
    t.file(b"a/d.bin", &[0xcd; 70_000]);
    let bytes = image_of(&t, 1);
    let image = Image::open(&bytes).unwrap();
    let range = |p: &[u8]| {
        let e = image.find(p).unwrap().unwrap();
        let (_, off, len) = image.data_range(&e).unwrap();
        (off as usize, len as usize)
    };
    let (big, big_len) = range(b"a/big.bin");
    let (small, _) = range(b"a/c.txt");
    let end = big + big_len;
    let page_end = end.div_ceil(4096) * 4096;
    assert!(
        small >= page_end,
        "the small file starts after the big one's last 4 KiB"
    );
    assert!(bytes[end..page_end].iter().all(|&b| b == 0));
    // Every large file of a generated tree keeps the rule.
    let mut cases = Cases::new(11);
    for _ in 0..10 {
        let tree = cases.tree(200);
        let bytes = image_of(&tree, 2);
        let image = Image::open(&bytes).unwrap();
        let mut large = 0;
        for number in 0..image.number_space() {
            let Ok(e) = image.entry(number) else { continue };
            let Some((_, off, len)) = image.data_range(&e) else {
                continue;
            };
            if len < PAGE {
                continue;
            }
            let end = (off + len) as usize;
            let page_end = end.div_ceil(4096) * 4096;
            assert!(
                bytes[end..page_end.min(bytes.len())]
                    .iter()
                    .all(|&b| b == 0)
            );
            large += 1;
        }
        assert!(large > 0, "the generated tree has large files");
    }
}

#[test]
fn the_digest_follows_content_names_and_modes_but_not_times() {
    let base = Image::open(&image_of(&sample(), 1)).unwrap().digest();
    let mut later = sample();
    later.modified = (1_700_000_000, 5);
    assert_eq!(Image::open(&image_of(&later, 1)).unwrap().digest(), base);
    let mut edited = sample();
    edited.file(b"src/main.rs", b"fn main() { }\n");
    assert_ne!(Image::open(&image_of(&edited, 1)).unwrap().digest(), base);
    let mut renamed = sample();
    renamed.remove(b"README.md").file(b"README.txt", b"hello\n");
    assert_ne!(Image::open(&image_of(&renamed, 1)).unwrap().digest(), base);
    let sample_bytes = image_of(&sample(), 1);
    let file = Image::open(&sample_bytes).unwrap();
    let readme = file.find(b"README.md").unwrap().unwrap();
    // A file's digest is the SHA-256 of its bytes alone.
    assert_eq!(
        hex(&readme.digest()),
        "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"
    );
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Every generated tree reads back exactly: each node by its path, with its kind and bytes; each
/// folder lists its entries in order; numbers and paths name the same entries.
#[test]
fn generated_trees_read_back_exactly() {
    let mut cases = Cases::new(1);
    let mut nodes = 0;
    for _ in 0..200 {
        let tree = cases.tree(150);
        let bytes = image_of(&tree, 3);
        let image = Image::open(&bytes).unwrap();
        image.verify().unwrap();
        let mut held = 1u32;
        for (path, node) in tree.nodes() {
            let found = image.find(path).unwrap();
            match node {
                Node::Other => assert!(found.is_none()),
                Node::File(b, mode) => {
                    let e = found.unwrap();
                    assert_eq!(image.content(&e).unwrap(), b.as_slice());
                    assert_eq!(e.mode(), *mode);
                    held += 1;
                }
                Node::Folder(_) => {
                    let e = found.unwrap();
                    assert_eq!(e.kind(), Kind::Folder);
                    let listed: Vec<Vec<u8>> = image
                        .list(&e)
                        .unwrap()
                        .map(|c| c.unwrap().path().to_vec())
                        .collect();
                    let mut sorted = listed.clone();
                    sorted.sort();
                    assert_eq!(listed, sorted);
                    held += 1;
                }
                Node::Fifo(mode) | Node::Socket(mode) => {
                    let e = found.unwrap();
                    let kind = if matches!(node, Node::Fifo(_)) {
                        Kind::Fifo
                    } else {
                        Kind::Socket
                    };
                    assert_eq!((e.kind(), e.mode(), e.size()), (kind, *mode, 0));
                    assert!(image.data_range(&e).is_none(), "a node holds no data");
                    held += 1;
                    nodes += 1;
                }
                Node::Symlink(t) => {
                    let e = found.unwrap();
                    assert_eq!(image.link_target(&e).unwrap(), t.as_slice());
                    held += 1;
                }
            }
            if let Some(e) = found {
                assert_eq!(image.entry(e.number()).unwrap().path(), path.as_slice());
            }
        }
        assert_eq!(image.len(), held);
    }
    assert!(nodes > 0, "the generated trees hold nodes");
}

#[test]
fn a_failing_source_is_an_error_with_its_kind() {
    let mut t = sample();
    t.fail(b"src", Fault::List(SourceErrorKind::Denied));
    match snapshot_with(&t, &MemSink::new(), 2) {
        Err(BuildError::Source { path, error }) => {
            assert_eq!(path, b"src");
            assert_eq!(error.kind, SourceErrorKind::Denied);
        }
        other => panic!("{other:?}"),
    }
    let mut t = sample();
    t.fail(b"README.md", Fault::Open(SourceErrorKind::NotFound));
    assert!(matches!(
        snapshot_with(&t, &MemSink::new(), 2),
        Err(BuildError::Source { error, .. }) if error.kind == SourceErrorKind::NotFound
    ));
}

/// The digest of a folder is the root digest of its image, on any number of threads, with no
/// image written; a failing source is the snapshot's error.
#[test]
fn the_digest_of_a_folder_is_its_images() {
    for seed in 0..20 {
        let tree = Cases::new(seed).tree(60);
        let image = image_of(&tree, 1);
        let want = Image::open(&image).unwrap().digest();
        assert_eq!(digest(&tree).unwrap(), want, "seed {seed}");
        assert_eq!(digest_with(&tree, 3).unwrap(), want, "seed {seed}");
    }
    let mut t = sample();
    t.fail(b"src", Fault::List(SourceErrorKind::Denied));
    assert!(matches!(
        digest(&t),
        Err(BuildError::Source { error, .. }) if error.kind == SourceErrorKind::Denied
    ));
}

#[test]
fn a_file_that_changes_while_it_is_read_fails_the_snapshot() {
    for fault in [Fault::Grows(3), Fault::Shrinks(2)] {
        let mut t = sample();
        t.fail(b"src/main.rs", fault);
        assert_eq!(
            snapshot_with(&t, &MemSink::new(), 2),
            Err(BuildError::Changed {
                path: b"src/main.rs".to_vec()
            })
        );
    }
}

#[test]
fn a_full_disk_fails_the_snapshot_as_full() {
    match snapshot_with(&sample(), &MemSink::with_limit(1000), 2) {
        Err(BuildError::Sink(e)) => assert_eq!(e.kind, SinkErrorKind::Full),
        other => panic!("{other:?}"),
    }
}

#[test]
fn what_an_image_cannot_hold_is_named_not_dropped() {
    let made = snapshot_with(&sample(), &MemSink::new(), 1).unwrap();
    assert_eq!(made.skipped, vec![b"pipe".to_vec()]);
}

#[test]
fn the_image_reads_the_same_at_two_addresses() {
    let bytes = image_of(&sample(), 1);
    let elsewhere = {
        // Another allocation, at another address, of the same bytes.
        let mut v = vec![0u8; bytes.len() + 3];
        v[3..].copy_from_slice(&bytes);
        v
    };
    let a = Image::open(&bytes).unwrap();
    let b = Image::open(&elsewhere[3..]).unwrap();
    for n in 0..a.number_space() {
        let (x, y) = (a.entry(n).unwrap(), b.entry(n).unwrap());
        assert_eq!(x.path(), y.path());
        if x.kind() == Kind::File {
            assert_eq!(a.content(&x).unwrap(), b.content(&y).unwrap());
        }
    }
}

#[test]
fn the_read_set_records_entries_and_gives_their_ranges() {
    let bytes = image_of(&sample(), 1);
    let image = Image::open(&bytes).unwrap();
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()))
        .map(|_| AtomicU64::new(0))
        .collect();
    let misses: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &misses);
    let main = image.find(b"src/main.rs").unwrap().unwrap();
    reads.record(Access::Open, main.number());
    assert!(reads.contains(main.number()));
    assert_eq!(reads.numbers().collect::<Vec<_>>(), vec![main.number()]);
    let ranges: Vec<_> = reads.ranges(&image).collect();
    assert_eq!(ranges, vec![image.data_range(&main).unwrap()]);
    assert!(!reads.is_incomplete());
    reads.record(Access::Stat, 1 << 30);
    assert!(
        reads.is_incomplete(),
        "a number the bits cannot hold is not dropped silently"
    );
}

#[test]
fn damaged_headers_are_refused_by_identity() {
    let bytes = image_of(&sample(), 1);
    assert_eq!(Image::open(b"short").err(), Some(Error::NotAnImage));
    let mut wrong = bytes.clone();
    wrong[0] = b'X';
    assert_eq!(Image::open(&wrong).err(), Some(Error::NotAnImage));
    let mut v2 = bytes.clone();
    // Version 1 is no longer read (no backwards compatibility before a product is public).
    v2[8] = 1;
    assert_eq!(
        Image::open(&v2).err(),
        Some(Error::UnsupportedVersion { found: 1 })
    );
    let cut = &bytes[..bytes.len() - 1];
    assert!(matches!(Image::open(cut), Err(Error::Damaged { .. })));
}

/// The fake passes the same contract as the adapter on the machine.
#[test]
fn the_fake_tree_passes_the_source_contract() {
    let mut cases = Cases::new(31);
    for _ in 0..20 {
        let tree = cases.tree(100);
        poet_vm_testkit::image::check_source(&tree, &tree);
    }
    let sink = MemSink::new();
    poet_vm_testkit::image::check_sink(&sink, &|| sink.bytes());
}
