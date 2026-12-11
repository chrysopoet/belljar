//! What the clear after a world gives back (ADR 0036): runs a world that touches `MIB` MiB, and
//! prints one JSON line with the process's footprint growth right after the world and once its
//! clear has ended (1 s later). The clear zeroes the blocks from the host and marks them
//! `MADV_FREE_REUSABLE` while the VM still maps them (ADR 0016, ADR 0029).
//!
//!     clear_release MIB

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("clear_release: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};
    use belljar_hvf::footprint::process_footprint;
    use std::time::Duration;

    let mib = std::env::args().nth(1).expect("usage: clear_release MIB");
    let dir = std::env::temp_dir().join(format!("belljar-clear-release-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let image = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&image, carboy_testkit::image_of(&tree, 1)).expect("write image");
    let mut platform = belljar_hvf::HvfPlatform::new().expect("the hypervisor");
    let small = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(&image);
    platform.run(&small).expect("the first world");
    std::thread::sleep(Duration::from_millis(500));
    let before = process_footprint() as i64;
    let touch = World::new(belljar_testkit::TOUCH_BIG.to_vec())
        .image(&image)
        .args(vec![b"touch_big".to_vec(), mib.into_bytes()]);
    let out = platform.run(&touch).expect("the world runs");
    assert_eq!(out.status, 0);
    let after_world = process_footprint() as i64 - before;
    std::thread::sleep(Duration::from_secs(1));
    let after_clear = process_footprint() as i64 - before;
    println!("{{\"after_world_bytes\":{after_world},\"after_clear_bytes\":{after_clear}}}");
    let _ = std::fs::remove_dir_all(&dir);
}
