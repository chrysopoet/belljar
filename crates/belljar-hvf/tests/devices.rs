//! The devices under `/dev` on the hypervisor: `/dev/urandom` read through the sentry
//! reaches the host as the call it is, and `/dev/zero` and `/dev/null` answer in the guest. Runs on
//! macOS on Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

/// A small image: the program needs one, and reads nothing of it.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-devices-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

#[test]
fn random_zero_and_null_answer_as_linux_does() {
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::DEVICES.to_vec()).image(image());
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(
        (
            out.status,
            String::from_utf8_lossy(&out.output).into_owned()
        ),
        (0, "devices ok\n".to_string())
    );
}
