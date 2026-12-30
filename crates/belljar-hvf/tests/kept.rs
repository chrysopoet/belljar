//! Kept vCPUs: threads started across worlds take vCPUs made earlier, so the process's
//! footprint does not grow with each start. Before, every start made and destroyed a vCPU, and
//! each pair grew the footprint by about 12.6 KiB, up to about 33 MiB. Its own file, because the
//! footprint is the whole process's.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_hvf::footprint::process_footprint;

#[test]
fn thread_starts_across_worlds_do_not_grow_the_footprint() {
    let dir = std::env::temp_dir().join(format!("belljar-kept-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let image = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&image, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    let world = World::new(belljar_testkit::THREADS.to_vec())
        .image(&image)
        .args(vec![
            b"threads".to_vec(),
            b"create".to_vec(),
            b"300".to_vec(),
        ]);
    let mut platform = HvfPlatform::new().expect("the platform");
    // The first world makes the kept vCPU and the region.
    assert_eq!(platform.run(&world).expect("the first world").status, 0);
    let before = process_footprint();
    for _ in 0..10 {
        let out = platform.run(&world).expect("the world runs");
        assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    }
    let grown = process_footprint().saturating_sub(before);
    // 3,000 starts that each made a vCPU grew it by about 26 MiB.
    assert!(
        grown < 1 << 20,
        "3,000 thread starts grew the footprint by {grown} bytes"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
