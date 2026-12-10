//! The sentry's memory calls on the hypervisor (ADR 0010): the program that checks each call's
//! answer, a block given back to the host, and the zero bytes of a mapping after that. Runs on
//! macOS on Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::{HvfPlatform, WARM_RESERVE};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A small image: the programs need one, and do not read it.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-heap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

#[test]
fn every_memory_call_gives_the_answer_its_linux_program_expects() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::HEAP.to_vec()).image(image());
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "a check failed:\n{text}");
    assert!(text.contains("failed: 0"), "{text}");
}

#[test]
fn a_block_given_back_reads_as_zero_when_it_is_mapped_again() {
    let _turn = turn();
    // A reserve of nothing: every freed block is given back once it has been free for the hold.
    let mut platform = HvfPlatform::new()
        .expect("the platform")
        .with_warm_reserve(0);
    let world = World::new(belljar_testkit::HEAP_RELEASE.to_vec()).image(image());
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(
        out.status, 0,
        "a page after the give-back was not zero, or a call failed"
    );
}

#[test]
fn the_warm_reserve_of_a_world_is_64_mib() {
    assert_eq!(WARM_RESERVE, 64 << 20);
}

/// ADR 0029: a world maps and touches 1 GiB, many times the old 64 MiB region, its pages read as
/// zero after it maps them again, and a second world on the platform finds the memory zeroed.
#[test]
fn a_world_maps_and_touches_one_gib_backed_on_first_touch() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    for _ in 0..2 {
        let world = World::new(belljar_testkit::TOUCH_BIG.to_vec())
            .image(image())
            .args(vec![b"touch_big".to_vec(), b"1024".to_vec()]);
        let out = platform.run(&world).expect("the world runs");
        let text = String::from_utf8_lossy(&out.output);
        assert_eq!(out.status, 0, "check {} failed: {text}", out.status);
        assert!(text.contains("\"mib\":1024"), "{text}");
    }
}

/// ADR 0029: a touch of an address nothing maps is the program's fault, and is never backed.
#[test]
fn a_touch_of_an_address_nothing_maps_is_the_programs_fault() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::TOUCH_BIG.to_vec())
        .image(image())
        .args(vec![b"touch_big".to_vec(), b"1".to_vec(), b"u".to_vec()]);
    match platform.run(&world) {
        Err(belljar::Error::GuestFault { far, .. }) => assert_eq!(far, 0x1_0000_0000),
        other => panic!("not a fault: {other:?}"),
    }
}
