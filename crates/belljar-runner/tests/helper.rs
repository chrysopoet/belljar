//! Full `belljar::Platform` contract suite exercised over `HelperPlatform` and the real
//! `belljar-runner` helper binary on macOS Apple silicon.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;

use belljar_runner::{HelperPlatform, entitlement};

#[test]
fn helper_platform_passes_the_full_belljar_platform_contract() {
    let dir = std::env::temp_dir().join(format!("belljar-runner-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");

    let raw = PathBuf::from(env!("CARGO_BIN_EXE_belljar-runner"));
    let signed = dir.join("belljar-runner-signed");
    entitlement::stage_signed_copy(&raw, &signed).expect("stage signed belljar-runner");

    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let image = dir.join("contract.img");
    std::fs::write(&image, belljar_testkit::image::image_of(&tree, 1)).expect("write image");

    let mut platform = HelperPlatform::new(&signed).expect("start HelperPlatform");
    belljar_testkit::check_platform_contract(&mut platform, &image);

    let _ = std::fs::remove_dir_all(&dir);
}
