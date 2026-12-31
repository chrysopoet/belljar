//! Full `poet_vm::Platform` contract suite exercised over `HelperPlatform` and the real
//! App Sandbox-confined `poet-vm-runner` helper binary on macOS Apple silicon.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;

use poet_vm_runner::HelperPlatform;
use poet_vm_runner::entitlement::{self, SandboxGrants};

#[test]
fn helper_platform_passes_the_full_poet_vm_platform_contract() {
    let dir = std::env::temp_dir().join(format!("poet-vm-runner-contract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");

    let raw = PathBuf::from(env!("CARGO_BIN_EXE_poet-vm-runner"));
    let signed = dir.join("poet-vm-runner-signed");
    // The platform contract suite creates temporary layer and snapshot files under temp_dir.
    let grants = SandboxGrants::new().read_write(std::env::temp_dir());
    entitlement::stage_signed_copy_with_grants(&raw, &signed, &grants)
        .expect("stage sandboxed poet-vm-runner");

    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let image = dir.join("contract.img");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");

    let mut platform = HelperPlatform::new(&signed).expect("start HelperPlatform");
    poet_vm_testkit::check_platform_contract(&mut platform, &image);

    let _ = std::fs::remove_dir_all(&dir);
}
