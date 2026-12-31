//! An image with a base (ADR kpw8): a world maps an image carboy refreshed from an earlier one
//! together with that earlier image, its base, and sees one tree. Runs on macOS on Apple silicon.
//! One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Error, Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_image::build::{Previous, Refresh};
use poet_vm_testkit::image::{FakeTree, MemSink};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// 256 KiB of a pattern no page repeats, so a page read from the wrong place shows.
fn big() -> Vec<u8> {
    (0..256u32 << 10).map(|i| (i ^ (i >> 9)) as u8).collect()
}

/// The first tree: a file to change, a large file and the program `cat`, which stay.
fn first() -> FakeTree {
    let mut tree = FakeTree::new();
    tree.file(b"README.md", b"hello\n")
        .file(b"data/big.bin", &big())
        .file(b"bin/cat", poet_vm_testkit::CAT)
        .set_mode(b"bin/cat", 0o755);
    tree
}

/// The image of `tree` at `dir/name`, and its bytes.
fn write_image(dir: &Path, name: &str, tree: &FakeTree) -> (PathBuf, Vec<u8>) {
    let path = dir.join(name);
    let bytes = poet_vm_testkit::image::image_of(tree, 1);
    std::fs::write(&path, &bytes).expect("write image");
    (path, bytes)
}

/// The base, and an image over it with `README.md` changed and a file added: the image keeps the
/// large file and the program in the base.
fn image_on_base(dir: &Path) -> (PathBuf, PathBuf) {
    let (base_path, base_bytes) = write_image(dir, "base.img", &first());
    let mut next = first();
    next.file(b"README.md", b"changed\n")
        .file(b"new.txt", b"new\n");
    let base = poet_vm_image::Image::open(&base_bytes).expect("the base opens");
    let sink = MemSink::new();
    let done = poet_vm_image::build::refresh_with(
        Previous {
            image: &base,
            written: (i64::MAX / 2, 0),
        },
        &next,
        &sink,
        1,
    )
    .expect("refresh");
    let Refresh::Made(made) = done else {
        panic!("the tree changed");
    };
    assert!(
        made.base.is_some(),
        "the refreshed image keeps data in its base"
    );
    let path = dir.join("over.img");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    let bytes = std::fs::read(&path).unwrap();
    assert!(
        bytes.len() < big().len(),
        "the large file's bytes are in the base, not in the image"
    );
    (path, base_path)
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bj-base-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// A world over an image and its base reads the changed file from the image, the unchanged large
/// file from the base, runs a program the base holds, and maps the large file's pages from the
/// base; a second world on the platform maps the pair again unchanged.
#[test]
fn a_world_sees_one_tree_from_an_image_and_its_base() {
    let _turn = turn();
    let dir = scratch("tree");
    let (image, base) = image_on_base(&dir);
    let mut platform = HvfPlatform::new().expect("the platform");
    let cat = |path: &str| {
        World::at(b"/bin/cat".to_vec())
            .args(vec![b"cat".to_vec(), path.as_bytes().to_vec()])
            .image(&image)
            .base(&base)
    };
    for _ in 0..2 {
        let out = platform.run(&cat("/README.md")).expect("the world runs");
        assert_eq!((out.status, out.output.as_slice()), (0, &b"changed\n"[..]));
    }
    let out = platform.run(&cat("/new.txt")).expect("the world runs");
    assert_eq!(out.output, b"new\n");
    let out = platform.run(&cat("/data/big.bin")).expect("the world runs");
    assert_eq!(out.status, 0);
    assert!(
        out.output == big(),
        "the large file comes from the base whole"
    );
    let mapped = World::new(poet_vm_testkit::MAP_FILES.to_vec())
        .args(vec![b"map_files".to_vec(), b"map".to_vec()])
        .dir(b"/data".to_vec())
        .image(&image)
        .base(&base);
    let out = platform.run(&mapped).expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image that keeps data in a base is refused before anything runs when it is given none, or
/// another; an image with no base reads as it is when one is given.
#[test]
fn an_image_given_no_base_or_another_is_refused() {
    let _turn = turn();
    let dir = scratch("refused");
    let (image, base) = image_on_base(&dir);
    let mut other = FakeTree::new();
    other.file(b"README.md", b"other\n");
    let (other, _) = write_image(&dir, "other.img", &other);
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = || {
        World::new(poet_vm_testkit::CAT.to_vec())
            .args(vec![b"cat".to_vec(), b"/README.md".to_vec()])
    };
    for given in [None, Some(&other)] {
        let mut w = world().image(&image);
        if let Some(b) = given {
            w = w.base(b);
        }
        match platform.run(&w) {
            Err(Error::ImageBaseMismatch { path }) => assert_eq!(path, image),
            got => panic!("not refused for its base ({given:?}): {got:?}"),
        }
    }
    let out = platform
        .run(&world().image(&base).base(&other))
        .expect("an image with no base ignores one");
    assert_eq!(out.output, b"hello\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A world over an image and its base writes a layer over the pair, and the next world goes on
/// from that layer over the same pair.
#[test]
fn a_layer_over_an_image_and_its_base_goes_on_in_the_next_world() {
    let _turn = turn();
    let dir = scratch("layer");
    let (image, base) = image_on_base(&dir);
    let original_base = std::fs::read(&base).expect("base before write");
    let original_image = std::fs::read(&image).expect("image before write");
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the platform");
    let wrote = World::new(poet_vm_testkit::WRITE_TREE.to_vec())
        .args(vec![b"write_tree".to_vec(), b"/data/big.bin".to_vec()])
        .image(&image)
        .base(&base)
        .layer(&layer);
    let out = platform.run(&wrote).expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    assert!(layer.exists());
    let cat = |path: &str| {
        World::at(b"/bin/cat".to_vec())
            .args(vec![b"cat".to_vec(), path.as_bytes().to_vec()])
            .image(&image)
            .base(&base)
    };
    let out = platform
        .run(&cat("/out/greeting.txt").resume_layer(&layer))
        .expect("the world goes on from the layer");
    assert_eq!(out.output, b"hello, layer\nagain\n");
    let out = platform
        .run(&cat("/data/big.bin").resume_layer(&layer))
        .expect("the world goes on from the layer");
    let mut patched = big();
    patched[..5].copy_from_slice(b"PATCH");
    assert!(out.output == patched, "only the first five bytes changed");
    let readme = platform
        .run(&cat("/README.md").resume_layer(&layer))
        .expect("changed image file");
    assert_eq!(readme.output, b"HELLO");

    // Keep the first layer alive while a sibling starts from the same immutable pair.
    let sibling = dir.join("sibling.layer");
    let clean = platform
        .run(&cat("/data/big.bin").layer(&sibling))
        .expect("new layer");
    assert_eq!(clean.status, 0);
    assert!(clean.output == big(), "the original base file");
    let clean = platform
        .run(&cat("/README.md").resume_layer(&sibling))
        .expect("sibling reads the delta");
    assert_eq!(clean.output, b"changed\n");
    assert!(std::fs::read(&base).expect("base after write") == original_base);
    assert!(std::fs::read(&image).expect("image after write") == original_image);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A world over an image and its base is kept where it waits, and a clone given the same pair
/// goes on from it; a clone given the image alone is refused for its base.
#[test]
fn a_clone_goes_on_over_the_snapshots_image_and_base() {
    let _turn = turn();
    let dir = scratch("clone");
    let (image, base) = image_on_base(&dir);
    let path = dir.join("kept.snapshot");
    let mut platform = HvfPlatform::new().expect("the platform");
    let snap = platform
        .snapshot(
            &World::new(poet_vm_testkit::PAUSE.to_vec())
                .args(vec![b"pause".to_vec(), b"1".to_vec()])
                .image(&image)
                .base(&base),
            &path,
        )
        .expect("the world is kept");
    assert_eq!(snap.output, b"ready 1\n");
    let clone = platform
        .run(
            &World::clone_of(&path)
                .image(&image)
                .base(&base)
                .input(b"w 1 ".to_vec()),
        )
        .expect("the clone runs");
    assert_eq!(
        (clone.status, clone.output.as_slice()),
        (0, &b"read 4\n"[..])
    );
    match platform.run(&World::clone_of(&path).image(&image).input(b"w 1 ".to_vec())) {
        Err(Error::ImageBaseMismatch { .. }) => {}
        got => panic!("not refused for its base: {got:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
