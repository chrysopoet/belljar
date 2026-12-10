//! A caller of belljar: it runs a program over a tree in a world, reads the output and the read
//! set back, and asks for a run that cannot happen. Only the library crates, never the command.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;

#[test]
fn a_caller_runs_a_program_over_a_tree_and_reads_back_what_it_did() {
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
