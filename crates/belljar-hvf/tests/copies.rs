//! The sentry's own `memcpy` (ADR 0082) in a real world: a read copies every byte asked for, at
//! every alignment of the file and of the buffer and at lengths around each step of the copy, and
//! leaves the bytes beside it alone; a fork's write copies a whole block, every byte. One VM per
//! process, so this file's tests run one after the other.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use std::sync::Mutex;

/// One world at a time in this process.
static ONE: Mutex<()> = Mutex::new(());

fn run(world: &World) -> (i32, String) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform.run(world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

/// An image with `c.bin`, whose byte i is `i * 7 % 253`, in a scratch folder of its own.
fn image(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-copies-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let mut tree = carboy_testkit::FakeTree::new();
    let bytes: Vec<u8> = (0..70_001usize).map(|i| (i * 7 % 253) as u8).collect();
    tree.file(b"c.bin", &bytes);
    let image = dir.join("tree.img");
    std::fs::write(&image, carboy_testkit::image_of(&tree, 1)).expect("the image");
    image
}

#[test]
fn a_read_copies_every_byte_at_every_alignment_and_nothing_beside() {
    let image = image("read");
    let world = World::new(belljar_testkit::COPIES.to_vec())
        .args(vec![
            b"copies".to_vec(),
            b"read".to_vec(),
            b"c.bin".to_vec(),
        ])
        .image(&image);
    let (status, text) = run(&world);
    // 16 file offsets, 16 buffer offsets, 19 lengths.
    assert_eq!((status, text.trim()), (0, "{\"copies\":4864}"));
    let _ = std::fs::remove_dir_all(image.parent().expect("its folder"));
}

#[test]
fn a_forks_write_copies_the_whole_block() {
    let image = image("fork");
    let world = World::new(belljar_testkit::COPIES.to_vec())
        .args(vec![b"copies".to_vec(), b"fork".to_vec()])
        .image(&image);
    let (status, text) = run(&world);
    assert_eq!((status, text.trim()), (0, "{\"copies\":2}"));
    let _ = std::fs::remove_dir_all(image.parent().expect("its folder"));
}

/// ADR 0083: with a second thread alive, a fork's block copy is made after the lock, and two
/// threads that write one shared block at once, and the parent that writes it too, each keep every
/// byte. A counts build shows the copies made outside the lock.
#[test]
fn a_forks_copies_after_the_lock_keep_every_byte() {
    let image = image("threads");
    let world = World::new(belljar_testkit::COPIES.to_vec())
        .args(vec![
            b"copies".to_vec(),
            b"threads".to_vec(),
            b"40".to_vec(),
        ])
        .image(&image);
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output).into_owned();
    assert_eq!((out.status, text.trim()), (0, "{\"copies\":40}"));
    if let Some(counts) = out.counts {
        let value = |name: &str| {
            counts
                .counters
                .iter()
                .find(|c| c.name == name)
                .expect("the count")
                .value
        };
        // Each round copies 4 blocks in the child and 4 in the parent; a few go back.
        let (outside, dropped) = (value("block_copies_outside"), value("block_copies_dropped"));
        assert!(outside >= 40 * 8, "copies after the lock: {outside}");
        assert!(dropped < outside, "{dropped} of {outside} dropped");
    }
    let _ = std::fs::remove_dir_all(image.parent().expect("its folder"));
}
