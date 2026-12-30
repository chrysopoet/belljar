//! The same static Linux program runs with disjoint authority on successive calls.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::image::{FakeTree, MemSink};
use belljar_testkit::{CAT, SCOPED};

#[test]
fn one_reader_and_its_child_cannot_widen_or_reuse_a_grant() {
    let path = std::env::temp_dir().join(format!("belljar-scoped-{}.img", std::process::id()));
    let mut tree = FakeTree::new();
    tree.file(b"work/input", b"allowed");
    tree.file(b"work/other", b"other");
    tree.symlink(b"work/link", b"other");
    let sink = MemSink::new();
    belljar_image::build::snapshot_with(&tree, &sink, 1).unwrap();
    let image = sink.into_bytes();
    std::fs::write(&path, &image).unwrap();
    let mut vm = HvfPlatform::new().unwrap();
    let input = b"/work/input";
    let other = b"/work/other";
    let cat = |file: &[u8]| {
        World::new(CAT.to_vec())
            .image(&path)
            .args(vec![b"cat".to_vec(), file.to_vec()])
    };
    let allowed = vm.read_step(&cat(input), input).unwrap();
    assert_eq!(
        (allowed.status, allowed.output.as_slice()),
        (0, &b"allowed"[..])
    );
    let denied = vm.read_step(&cat(other), input).unwrap();
    assert_eq!(denied.status, 1);
    assert!(denied.output.is_empty());
    let child = World::new(SCOPED.to_vec()).image(&path);
    let out = vm.read_step(&child, input).unwrap();
    assert_eq!(out.status, 0);
    assert_eq!(out.output, b"child ok");
    assert!(vm.read_step(&cat(input), b"/work/link").is_err());
    assert!(vm.read_step(&cat(input), b"/work/../work/input").is_err());
    assert_eq!(vm.read_step(&cat(input), other).unwrap().status, 1);
    assert_eq!(vm.read_step(&cat(other), other).unwrap().output, b"other");
    assert_eq!(vm.run(&cat(input)).unwrap().output, b"allowed");
    assert_eq!(std::fs::read(&path).unwrap(), image);
    std::fs::remove_file(path).unwrap();
}
