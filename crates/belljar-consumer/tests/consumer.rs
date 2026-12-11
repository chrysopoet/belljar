//! A caller of belljar: it runs a program over a tree in a world, reads the output and the read
//! set back, asks for a run that cannot happen, and ends a run at a time limit of its own. Only the library crates, never the command.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Cancel, Error, Platform, World};
use belljar_hvf::HvfPlatform;

/// One VM per process: the tests that make a platform take turns.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn a_caller_runs_a_program_over_a_tree_and_reads_back_what_it_did() {
    let _turn = turn();
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"a.txt", b"0123456789");
    tree.folder(b"dir");
    tree.file(b"dir/b.txt", b"abc");
    let dir = std::env::temp_dir().join(format!("belljar-consumer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("tree.img");
    std::fs::write(&image, carboy_testkit::image_of(&tree, 1)).expect("image");

    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(&World::new(belljar_testkit::READ_TREE.to_vec()).image(&image))
        .expect("the walk runs");
    let text = String::from_utf8_lossy(&out.output).to_string();
    assert!(text.contains("files=2"), "{text}");
    assert!(text.contains("bytes=13"), "{text}");
    assert!(
        out.reads.entries >= 4,
        "the read set holds the walk's lookups"
    );

    let refused = platform
        .run(&World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(dir.join("none.img")));
    assert!(matches!(refused, Err(Error::ImageUnreadable { .. })));
}

/// ADR 0056: a caller ends a run at a limit of its own with a cancel, and the run gives
/// `Cancelled`.
#[test]
fn a_caller_ends_a_run_at_its_own_time_limit() {
    let _turn = turn();
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"a.txt", b"x");
    let dir = std::env::temp_dir().join(format!("belljar-consumer-limit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("tree.img");
    std::fs::write(&image, carboy_testkit::image_of(&tree, 1)).expect("image");

    let limit = Cancel::new();
    let timer = {
        let limit = limit.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            limit.cancel();
        })
    };
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(belljar_testkit::FOREVER.to_vec())
        .image(&image)
        .cancelled_by(&limit);
    assert_eq!(platform.run(&world), Err(Error::Cancelled));
    timer.join().expect("the timer");
}
