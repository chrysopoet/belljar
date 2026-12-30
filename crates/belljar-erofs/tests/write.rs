//! The writer's rules, on images made in memory and in temporary folders. The kernel's reading of
//! the sidecar is in `mount.rs`, which runs in a Linux container.

use std::fs;
use std::path::PathBuf;

use belljar_erofs::{Error, sidecar, write_sidecar};
use belljar_image::Image;
use belljar_image::build::{Previous, Refresh, refresh_with};
use belljar_testkit::image::{FakeTree, MemSink, image_of};

const BLK: u64 = 4096;
const BIG: usize = 40_000;

/// A folder in a temporary path that the test removes when it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let path = std::env::temp_dir().join(format!("carboy-erofs-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("scratch folder");
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A tree with a file of 16 KiB or more, a small file with a tail, and an empty one.
fn tree() -> FakeTree {
    let mut tree = FakeTree::new();
    tree.file(b"big/data.bin", &vec![7u8; BIG]);
    tree.file(b"notes/todo.txt", b"write the sidecar\n");
    tree.file(b"notes/empty", b"");
    tree.symlink(b"notes/link", b"todo.txt");
    tree
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("four bytes"))
}

#[test]
fn the_sidecar_names_the_image_as_its_device_and_points_at_its_data() {
    let image_bytes = image_of(&tree(), 1);
    let image = Image::open(&image_bytes).expect("image");
    let made = sidecar(&image).expect("sidecar");
    let b = &made.bytes;

    // The superblock: EROFS's magic, 4 KiB blocks, the device table feature and one extra device.
    assert_eq!(u32_at(b, 1024), 0xE0F5_E1E2);
    assert_eq!(b[1024 + 12], 12);
    assert_ne!(u32_at(b, 1024 + 80) & 0x8, 0, "device table feature");
    assert_eq!(u16_at(b, 1024 + 86), 1, "one extra device");
    assert_eq!(
        u16_at(b, 1024 + 88),
        9,
        "the device slot is the ninth 128-byte slot"
    );

    // The device slot names the image's blocks and where they are mapped: after the sidecar.
    let slot = 9 * 128;
    let side_blocks = u32_at(b, 1024 + 36) as u64;
    assert_eq!(
        u32_at(b, slot + 64) as u64,
        (image_bytes.len() as u64).div_ceil(BLK),
        "the image's blocks"
    );
    assert_eq!(
        u32_at(b, slot + 68) as u64,
        side_blocks,
        "mapped after the sidecar"
    );
    assert_eq!(
        b.len() as u64,
        side_blocks * BLK,
        "the sidecar ends at its last block"
    );

    // The big file is referenced in the image, and the small ones are copied: nothing is lost.
    let s = made.stats;
    assert_eq!(s.len, b.len() as u64);
    assert_eq!(s.referenced_bytes, BIG as u64);
    assert_eq!(s.inodes, image.len() as u64, "one inode for every entry");
    assert_eq!(
        s.copied_bytes + s.inline_bytes,
        18,
        "the small file's bytes are copied"
    );
}

#[test]
fn the_same_image_gives_the_same_sidecar() {
    let image_bytes = image_of(&tree(), 1);
    let image = Image::open(&image_bytes).expect("image");
    assert_eq!(
        sidecar(&image).expect("first"),
        sidecar(&image).expect("second")
    );
}

#[test]
fn an_image_with_a_base_is_refused_and_no_file_is_written() {
    let scratch = Scratch::new("base");
    let mut base_tree = tree();
    let base_bytes = image_of(&base_tree, 1);
    let base = Image::open(&base_bytes).expect("base");

    // A refresh that changes one small file keeps the big file's data in the base.
    base_tree.file(b"notes/todo.txt", b"changed\n");
    let sink = MemSink::new();
    let previous = Previous {
        image: &base,
        written: (2_000_000, 0),
    };
    let Ok(Refresh::Made(_)) = refresh_with(previous, &base_tree, &sink, 1) else {
        panic!("the refresh makes an image");
    };
    let delta_bytes = sink.into_bytes();
    let delta = Image::open_on(&delta_bytes, &base).expect("delta on its base");

    let out = scratch.0.join("delta.erofs");
    match write_sidecar(&delta, &out) {
        Err(Error::NeedsBase { digest }) => assert_eq!(digest, base.digest()),
        other => panic!("expected NeedsBase, got {other:?}"),
    }
    assert!(!out.exists(), "no file at the path");
}

#[test]
fn an_image_with_shared_files_is_refused_and_no_file_is_written() {
    let scratch = Scratch::new("shared");
    let pack_bytes = image_of(&tree(), 1);
    let pack = Image::open(&pack_bytes).expect("pack");
    let source = belljar_image::place::ImageSource::new(&pack, 0);
    let root = belljar_testkit::image::FakeTree::new();
    let placed = belljar_image::place::Placed::new(&root)
        .at(b"pack", &source)
        .expect("a place");
    let sink = MemSink::new();
    belljar_image::build::snapshot_shared(&placed, &[pack], &sink, 1).expect("a composed image");
    let bytes = sink.into_bytes();
    let image = Image::open_with(&bytes, None, &[pack]).expect("with its shared image");

    let out = scratch.0.join("composed.erofs");
    match write_sidecar(&image, &out) {
        Err(Error::NeedsShared { digest }) => assert_eq!(digest, pack.digest()),
        other => panic!("expected NeedsShared, got {other:?}"),
    }
    assert!(!out.exists(), "no file at the path");
}

#[test]
fn a_sidecar_that_cannot_be_written_leaves_no_file() {
    let scratch = Scratch::new("write");
    let image_bytes = image_of(&tree(), 1);
    let image = Image::open(&image_bytes).expect("image");

    let missing = scratch.0.join("no-such-folder").join("image.erofs");
    match write_sidecar(&image, &missing) {
        Err(Error::Write { path, .. }) => assert_eq!(path, missing),
        other => panic!("expected Write, got {other:?}"),
    }
    assert!(!missing.exists());
}

#[test]
fn a_written_sidecar_is_the_sidecar_in_memory() {
    let scratch = Scratch::new("whole");
    let image_bytes = image_of(&tree(), 1);
    let image = Image::open(&image_bytes).expect("image");
    let out = scratch.0.join("image.img.erofs");

    let stats = write_sidecar(&image, &out).expect("write");
    let made = sidecar(&image).expect("sidecar");
    assert_eq!(fs::read(&out).expect("read back"), made.bytes);
    assert_eq!(stats, made.stats);
    assert!(
        !scratch.0.join("image.img.erofs.partial").exists(),
        "the partial file is renamed, not left"
    );
}
