//! The platform on the hypervisor: the contract every platform passes, a tree read whole over a
//! real image, a second world on the same platform, and the refusals. Runs on macOS on Apple
//! silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-hvf-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn write_image(tree: &belljar_testkit::image::FakeTree, name: &str) -> PathBuf {
    let path = scratch(name).join("tree.img");
    std::fs::write(&path, belljar_testkit::image::image_of(tree, 1)).expect("write image");
    path
}

fn readme_tree() -> belljar_testkit::image::FakeTree {
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    tree
}

/// The value of `key` in the walk program's output, such as `files=3`.
fn field(output: &[u8], key: &str) -> String {
    let text = String::from_utf8_lossy(output);
    text.split_whitespace()
        .find_map(|w| w.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
        .unwrap_or_else(|| panic!("{key} is in {text:?}"))
        .to_string()
}

#[test]
fn the_platform_passes_the_contract() {
    let _turn = turn();
    let image = write_image(&readme_tree(), "contract");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    belljar_testkit::check_platform_contract(&mut platform, &image);
}

#[test]
fn repeated_missing_opens_are_counted_without_exhausting_the_read_set() {
    let _turn = turn();
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.folder(b"d0000");
    tree.file(b"d0000/f000.txt", &[b'x'; 64]);
    let image = write_image(&tree, "misses");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(&World::new(belljar_testkit::BENCH_CALLS.to_vec()).image(&image))
        .expect("the calls run");
    assert_eq!(out.status, 0);
    assert_eq!(out.reads.misses, 100_000);
    assert!(!out.reads.incomplete);
}

#[test]
fn a_tree_is_read_whole_and_the_read_set_counts_it() {
    let _turn = turn();
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.folder(b"src");
    tree.file(b"src/main.rs", &[b'x'; 300]);
    tree.file(b"README.md", b"hello\n");
    tree.folder(b"deep");
    tree.folder(b"deep/er");
    tree.file(b"deep/er/leaf", &[b'y'; 5000]);
    let image = write_image(&tree, "tree");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(&World::new(belljar_testkit::READ_TREE.to_vec()).image(&image))
        .expect("the walk runs");
    assert_eq!(out.status, 0);
    assert_eq!(field(&out.output, "files"), "3");
    assert_eq!(field(&out.output, "bytes"), "5306");
    // Every folder and file was looked up: `.`, `..`, and the entries of the root and the folders.
    assert!(
        out.reads.entries >= 6,
        "the read set holds what the walk touched: {:?}",
        out.reads
    );
    assert!(!out.reads.incomplete);
    assert!(out.elapsed_ticks > 0 && out.frequency_hz > 0);
    // The run's ticks hold the walk's, which the program counted on the same clock, and little
    // more: a start tick from one clock and an end tick from another gave a count of hours.
    let walk: u64 = field(&out.output, "ticks")
        .parse()
        .expect("the walk's ticks");
    assert!(
        out.elapsed_ticks >= walk && out.elapsed_ticks - walk < out.frequency_hz / 10,
        "the run took {} ticks, the walk {walk}",
        out.elapsed_ticks
    );
}

#[test]
fn a_second_world_on_the_same_platform_runs_clean() {
    let _turn = turn();
    let image = write_image(&readme_tree(), "second");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&image);
    let first = platform.run(&world).expect("the first world");
    let second = platform.run(&world).expect("the second world");
    assert_eq!(first.output, second.output);
    assert_eq!(first.status, second.status);
}

#[test]
fn an_image_with_damaged_structure_is_refused_before_anything_runs() {
    let _turn = turn();
    let image = write_image(&readme_tree(), "damaged");
    let mut bytes = std::fs::read(&image).expect("read image");
    // The first byte is the image's magic: a damaged header is refused by carboy's own check.
    bytes[0] ^= 0xff;
    std::fs::write(&image, &bytes).expect("damage image");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&image);
    assert!(matches!(
        platform.run(&world),
        Err(Error::ImageDamaged { .. })
    ));
}

#[test]
fn a_file_that_is_not_an_image_is_refused() {
    let _turn = turn();
    let dir = scratch("notimage");
    let path = dir.join("not.img");
    std::fs::write(&path, b"this is not a carboy image at all").expect("write");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&path);
    assert!(matches!(
        platform.run(&world),
        Err(Error::ImageDamaged { .. })
    ));
}

#[test]
fn a_program_that_is_not_static_aarch64_is_refused_before_mapping() {
    let _turn = turn();
    let image = write_image(&readme_tree(), "notelf");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(b"#!/bin/sh\necho hi\n".to_vec()).image(&image);
    assert!(matches!(
        platform.run(&world),
        Err(Error::NotAarch64Program { .. })
    ));
}

#[test]
fn an_image_damaged_in_place_after_a_passing_world_is_checked_again() {
    // A world's image is checked once and then mapped without the check: damage made
    // in place after that must still be refused, through the change of the file's time.
    let _turn = turn();
    let image = write_image(&readme_tree(), "damaged-after");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&image);
    platform.run(&world).expect("the first world");
    let mut bytes = std::fs::read(&image).expect("read image");
    bytes[0] ^= 0xff;
    std::fs::write(&image, &bytes).expect("damage image in place");
    assert!(matches!(
        platform.run(&world),
        Err(Error::ImageDamaged { .. })
    ));
}

#[test]
fn a_damaged_image_renamed_over_a_passing_one_is_checked_again() {
    // Images are renamed into place (carboy), so a new file has a new inode, and its check runs.
    let _turn = turn();
    let image = write_image(&readme_tree(), "renamed-over");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&image);
    platform.run(&world).expect("the first world");
    let damaged = scratch("renamed-over").join("damaged.img");
    let mut bytes = std::fs::read(&image).expect("read image");
    bytes[0] ^= 0xff;
    std::fs::write(&damaged, &bytes).expect("write damaged");
    std::fs::rename(&damaged, &image).expect("rename over");
    assert!(matches!(
        platform.run(&world),
        Err(Error::ImageDamaged { .. })
    ));
}

/// A world writes markers into its stack, its heap and its data; the next world on the
/// same platform finds none of them, because each world gets a fresh, zeroed region. Fails if a
/// region is ever kept and reused without being zeroed.
#[test]
fn a_world_leaves_no_memory_for_the_next_one() {
    let _turn = turn();
    let image = write_image(&readme_tree(), "residue");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    // Both arguments have two bytes, so both worlds start with the same stack pointer.
    let writer = World::new(belljar_testkit::RESIDUE.to_vec())
        .image(&image)
        .args(vec![b"x".to_vec(), b"sc".to_vec()]);
    let reader = World::new(belljar_testkit::RESIDUE.to_vec())
        .image(&image)
        .args(vec![b"x".to_vec(), b"pk".to_vec()]);
    let wrote = platform.run(&writer).expect("the writing world");
    assert_eq!(wrote.status, 0);
    let read = platform.run(&reader).expect("the reading world");
    assert_eq!(read.status, 0);
    assert_eq!(
        String::from_utf8_lossy(&read.output),
        "0\n",
        "the reading world found the writer's markers"
    );
}

/// A world on another image gets that image, not the kept one.
#[test]
fn a_world_on_another_image_after_a_kept_one_reads_its_own() {
    let _turn = turn();
    let first = write_image(&readme_tree(), "kept-first");
    let second = write_image(&readme_tree(), "kept-second");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let a = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&first);
    let b = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&second);
    assert_eq!(platform.run(&a).expect("first image").status, 42);
    assert_eq!(platform.run(&b).expect("second image").status, 42);
    assert_eq!(platform.run(&a).expect("first image again").status, 42);
}
