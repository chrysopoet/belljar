//! Shared images (ADR k7qa): an image that takes the files of whole images placed in it keeps
//! their bytes where they are, has the root digest of a copy, and is refused without them.

use belljar_image::build::{
    BuildError, Previous, Refresh, SharedRef, Source, SourceEntry, SourceError, SourceFile,
    refresh_shared, snapshot_shared, snapshot_with,
};
use belljar_image::journal::{Hint, WalkReason};

const WALK: Hint = Hint::Everything(WalkReason::NoToken);
use belljar_image::place::{ImageSource, Placed};
use belljar_image::{Error, Holder, Image};
use belljar_testkit::image::{FakeTree, MemSink, image_of};

fn root_tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"bin/sh", &vec![1u8; 50_000])
        .file(b"etc/os-release", b"ID=test\n")
        .symlink(b"usr/bin/sh", b"../../bin/sh")
        .folder(b"toolchains")
        .fifo(b"run/pipe");
    t.modified = (1_000_000, 0);
    t
}

fn pack_tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"bin/rustc", &vec![2u8; 200_000])
        .file(b"lib/libstd.rlib", &vec![3u8; 100_000])
        .file(b"README", b"a toolchain\n");
    t.modified = (1_000_000, 0);
    t
}

fn own_tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"src/main.rs", b"fn main() {}\n")
        .file(b"assets/data.bin", &vec![4u8; 30_000]);
    t.modified = (1_000_000, 0);
    t
}

fn compose<'s>(root: &'s ImageSource, pack: &'s ImageSource, own: &'s FakeTree) -> Placed<'s> {
    Placed::new(root)
        .at(b"toolchains/rust", pack)
        .unwrap()
        .at(b"work", own)
        .unwrap()
}

/// Every file of `image` reads the same bytes as the same path of `copy`.
fn same_files(image: &Image<'_>, copy: &Image<'_>) {
    assert_eq!(image.len(), copy.len());
    for n in 0..copy.number_space() {
        let Ok(e) = copy.entry(n) else { continue };
        let got = image.find(e.path()).unwrap().expect("same path");
        assert_eq!(got.kind(), e.kind(), "{:?}", e.path());
        assert_eq!(got.mode(), e.mode());
        if let Ok(bytes) = copy.content(&e) {
            assert_eq!(image.content(&got).unwrap(), bytes);
        }
        if let Ok(target) = copy.link_target(&e) {
            assert_eq!(image.link_target(&got).unwrap(), target);
        }
    }
}

#[test]
fn an_image_takes_the_files_of_shared_images_in_place_with_the_digest_of_a_copy() {
    let root_bytes = image_of(&root_tree(), 1);
    let pack_bytes = image_of(&pack_tree(), 1);
    let root = Image::open(&root_bytes).unwrap();
    let pack = Image::open(&pack_bytes).unwrap();
    let (rs, ps, own) = (
        ImageSource::new(&root, 0),
        ImageSource::new(&pack, 1),
        own_tree(),
    );
    let placed = compose(&rs, &ps, &own);

    let sink = MemSink::new();
    let made = snapshot_shared(&placed, &[root, pack], &sink, 2).unwrap();
    let bytes = sink.into_bytes();
    let copy_sink = MemSink::new();
    let copied = snapshot_with(&placed, &copy_sink, 2).unwrap();
    let copy_bytes = copy_sink.into_bytes();

    assert_eq!(made.digest, copied.digest, "the digest of a copy");
    assert_eq!(made.files_shared, 5, "every file of the root and the pack");
    assert_eq!(made.files_read, 2, "only the own files are read");
    assert!(
        (bytes.len() as u64) < 350_000 / 4,
        "the bytes stay in the shared images: {} against a copy's {}",
        bytes.len(),
        copy_bytes.len()
    );

    let image = Image::open_with(&bytes, None, &[root, pack]).unwrap();
    image.verify().unwrap();
    assert_eq!(image.shared_count(), 2);
    assert_eq!(image.shared_digest(0), Some(root.digest()));
    assert_eq!(image.shared_digest(1), Some(pack.digest()));
    let rustc = image.find(b"toolchains/rust/bin/rustc").unwrap().unwrap();
    let (holder, off, len) = image.data_range(&rustc).unwrap();
    let in_pack = pack.find(b"bin/rustc").unwrap().unwrap();
    assert_eq!(holder, Holder::Shared(1));
    assert_eq!((off, len), {
        let (_, off, len) = pack.data_range(&in_pack).unwrap();
        (off, len)
    });
    let copy = Image::open(&copy_bytes).unwrap();
    same_files(&image, &copy);
}

#[test]
fn an_image_is_refused_without_its_shared_images_or_with_others() {
    let root_bytes = image_of(&root_tree(), 1);
    let pack_bytes = image_of(&pack_tree(), 1);
    let own_bytes = image_of(&own_tree(), 1);
    let root = Image::open(&root_bytes).unwrap();
    let pack = Image::open(&pack_bytes).unwrap();
    let other = Image::open(&own_bytes).unwrap();
    let (rs, ps, own) = (
        ImageSource::new(&root, 0),
        ImageSource::new(&pack, 1),
        own_tree(),
    );
    let sink = MemSink::new();
    snapshot_shared(&compose(&rs, &ps, &own), &[root, pack], &sink, 1).unwrap();
    let bytes = sink.into_bytes();

    let needs = |digest: [u8; 32]| Err::<(), _>(Error::NeedsShared { digest });
    let wrong = |digest: [u8; 32]| Err::<(), _>(Error::WrongShared { digest });
    let open = |shared: &[Image<'_>]| Image::open_with(&bytes, None, shared).map(|_| ());
    assert_eq!(Image::open(&bytes).map(|_| ()), needs(root.digest()));
    assert_eq!(open(&[root]), needs(pack.digest()));
    assert_eq!(open(&[pack, root]), wrong(root.digest()));
    assert_eq!(open(&[root, other]), wrong(pack.digest()));
    assert_eq!(open(&[root, pack, other]), wrong(other.digest()));
    assert_eq!(open(&[root, pack]), Ok(()));
}

#[test]
fn a_shared_image_that_is_not_whole_or_a_file_that_does_not_match_is_refused() {
    // An image with a base is not whole.
    let base_bytes = image_of(&pack_tree(), 1);
    let base = Image::open(&base_bytes).unwrap();
    let mut changed = pack_tree();
    changed.file(b"README", b"another\n");
    let sink = MemSink::new();
    let previous = Previous {
        image: &base,
        written: (2_000_000, 0),
    };
    let Refresh::Made(_) =
        belljar_image::build::refresh_with(previous, &changed, &sink, 1).unwrap()
    else {
        panic!("a refresh");
    };
    let delta_bytes = sink.into_bytes();
    let delta = Image::open_on(&delta_bytes, &base).unwrap();
    assert!(delta.base().is_some());
    let mut own = FakeTree::new();
    own.file(b"src/main.rs", b"fn main() {}\n");
    assert_eq!(
        snapshot_shared(&own, &[base, delta], &MemSink::new(), 1).map(|_| ()),
        Err(BuildError::SharedNotWhole { index: 1 })
    );

    // A source that names a file of another length, or an index no image has.
    struct Lying<'a>(&'a FakeTree, SharedRef);
    impl Source for Lying<'_> {
        fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
            self.0.list(path)
        }
        fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
            self.0.open(path)
        }
        fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
            self.0.read_link(path)
        }
        fn shared(&self, _: &[u8]) -> Option<SharedRef> {
            Some(self.1)
        }
    }
    let readme = base.find(b"README").unwrap().unwrap().number();
    for lie in [
        SharedRef {
            image: 0,
            number: readme,
        },
        SharedRef {
            image: 3,
            number: readme,
        },
        SharedRef {
            image: 0,
            number: 99_999,
        },
    ] {
        assert_eq!(
            snapshot_shared(&Lying(&own, lie), &[base], &MemSink::new(), 1).map(|_| ()),
            Err(BuildError::SharedMismatch {
                path: b"src/main.rs".to_vec()
            }),
            "{lie:?}"
        );
    }
}

#[test]
fn a_refresh_keeps_the_shared_files_in_place_and_writes_only_what_changed() {
    let root_bytes = image_of(&root_tree(), 1);
    let pack_bytes = image_of(&pack_tree(), 1);
    let root = Image::open(&root_bytes).unwrap();
    let pack = Image::open(&pack_bytes).unwrap();
    let (rs, ps) = (ImageSource::new(&root, 0), ImageSource::new(&pack, 1));
    let mut own = own_tree();
    let sink = MemSink::new();
    snapshot_shared(&compose(&rs, &ps, &own), &[root, pack], &sink, 1).unwrap();
    let first_bytes = sink.into_bytes();
    let first = Image::open_with(&first_bytes, None, &[root, pack]).unwrap();
    let previous = Previous {
        image: &first,
        written: (2_000_000, 0),
    };

    // Nothing changed: nothing is written.
    let sink = MemSink::new();
    let got = refresh_shared(
        previous,
        &WALK,
        &[root, pack],
        &compose(&rs, &ps, &own),
        &sink,
        1,
    )
    .unwrap();
    assert_eq!(got, Refresh::Unchanged);

    // One own file changed: the shared files stay in place, the rest in the line's base.
    own.file(b"src/lib.rs", b"pub fn f() {}\n");
    let sink = MemSink::new();
    let Refresh::Made(made) = refresh_shared(
        previous,
        &WALK,
        &[root, pack],
        &compose(&rs, &ps, &own),
        &sink,
        1,
    )
    .unwrap() else {
        panic!("a new image");
    };
    assert_eq!((made.files_shared, made.files_read), (5, 1));
    assert_eq!(made.base, Some(first.digest()));
    let bytes = sink.into_bytes();
    let next = Image::open_with(&bytes, Some(&first), &[root, pack]).unwrap();
    next.verify().unwrap();
    let copy_sink = MemSink::new();
    snapshot_with(&compose(&rs, &ps, &own), &copy_sink, 1).unwrap();
    let copy_bytes = copy_sink.into_bytes();
    same_files(&next, &Image::open(&copy_bytes).unwrap());

    // The pack no longer shared: its files are copied, and the image names only the root.
    let pack_copy = pack_tree();
    let placed = Placed::new(&rs)
        .at(b"toolchains/rust", &pack_copy)
        .unwrap()
        .at(b"work", &own)
        .unwrap();
    let sink = MemSink::new();
    let Refresh::Made(_) = refresh_shared(previous, &WALK, &[root], &placed, &sink, 1).unwrap()
    else {
        panic!("a new image");
    };
    let bytes = sink.into_bytes();
    let image = Image::open_with(&bytes, Some(&first), &[root]).unwrap();
    assert_eq!(image.shared_count(), 1);
    let rustc = image.find(b"toolchains/rust/bin/rustc").unwrap().unwrap();
    assert_ne!(image.data_range(&rustc).unwrap().0, Holder::Shared(1));
    same_files(&image, &Image::open(&copy_bytes).unwrap());
}

#[test]
fn places_hide_the_roots_entry_make_the_folders_that_lead_to_them_and_nest() {
    let mut root = FakeTree::new();
    root.file(b"opt/old/file", b"hidden")
        .file(b"etc/hosts", b"h");
    let mut a = FakeTree::new();
    a.file(b"x", b"a");
    let mut b = FakeTree::new();
    b.file(b"y", b"b");
    let placed = Placed::new(&root)
        .at(b"opt/old", &a)
        .unwrap()
        .at(b"opt/old/inner", &b)
        .unwrap()
        .at(b"new/deep/place", &b)
        .unwrap();
    let mut want = FakeTree::new();
    want.file(b"etc/hosts", b"h")
        .file(b"opt/old/x", b"a")
        .file(b"opt/old/inner/y", b"b")
        .file(b"new/deep/place/y", b"b");
    assert_eq!(
        belljar_image::build::digest(&placed).unwrap(),
        belljar_image::build::digest(&want).unwrap()
    );
    assert!(matches!(
        Placed::new(&root).at(b"a/../b", &a),
        Err(BuildError::BadName { .. })
    ));
    assert!(matches!(
        Placed::new(&root).at(b"", &a),
        Err(BuildError::BadName { .. })
    ));
    assert!(matches!(
        Placed::new(&root).at(b"p", &a).unwrap().at(b"p", &b),
        Err(BuildError::BadName { .. })
    ));
}

#[test]
fn an_image_source_and_placed_sources_pass_the_source_contract() {
    let tree = root_tree();
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).unwrap();
    belljar_testkit::image::check_source(&ImageSource::new(&image, 0), &tree);

    let (pack, own) = (pack_tree(), own_tree());
    let placed = Placed::new(&tree)
        .at(b"toolchains/rust", &pack)
        .unwrap()
        .at(b"work", &own)
        .unwrap();
    let mut want = root_tree();
    for (place, part) in [("toolchains/rust", &pack), ("work", &own)] {
        want.folder(place.as_bytes());
        for (path, node) in part.nodes() {
            let at = [place.as_bytes(), b"/", path].concat();
            match node {
                belljar_testkit::image::Node::File(b, _) => want.file(&at, b),
                belljar_testkit::image::Node::Folder(_) => want.folder(&at),
                _ => unreachable!("the parts hold files and folders"),
            };
        }
    }
    belljar_testkit::image::check_source(&placed, &want);
}
