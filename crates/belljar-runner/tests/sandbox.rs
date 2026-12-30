//! Verifies that `belljar-runner` enforces macOS App Sandbox confinement by default:
//! - refuses to launch when signed with `com.apple.security.hypervisor` alone (without
//!   `com.apple.security.app-sandbox`),
//! - embeds both `com.apple.security.app-sandbox` and `com.apple.security.hypervisor` on default
//!   staging,
//! - runs guests against explicitly granted read-only image directories, and
//! - is blocked by the OS sandbox from reading ungranted images or writing outside granted paths.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::process::Command;

use belljar::{Error, Platform, World};
use belljar_runner::entitlement::{self, SandboxGrants};
use belljar_runner::{HelperPlatform, RunnerError};

fn write_image(path: &std::path::Path, content: &[u8]) {
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", content);
    std::fs::write(path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
}

#[test]
fn default_runner_enforces_macos_app_sandbox_confinement() {
    let base = std::env::temp_dir().join(format!("belljar-sandbox-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let runner_dir = base.join("runner");
    let allowed_dir = base.join("allowed");
    let secret_dir = base.join("secret");
    std::fs::create_dir_all(&runner_dir).expect("runner_dir");
    std::fs::create_dir_all(&allowed_dir).expect("allowed_dir");
    std::fs::create_dir_all(&secret_dir).expect("secret_dir");

    let allowed_img = allowed_dir.join("allowed.img");
    let secret_img = secret_dir.join("secret.img");
    write_image(&allowed_img, b"allowed payload\n");
    write_image(&secret_img, b"top secret\n");

    let raw = PathBuf::from(env!("CARGO_BIN_EXE_belljar-runner"));

    // 1. A binary signed with hypervisor ONLY (missing app-sandbox) must be refused by default.
    let unsandboxed = runner_dir.join("belljar-runner-unsandboxed");
    std::fs::copy(&raw, &unsandboxed).expect("copy unsandboxed runner");
    entitlement::codesign_unsandboxed_hypervisor(&unsandboxed)
        .expect("codesign unsandboxed hypervisor");
    assert!(
        matches!(
            HelperPlatform::new(&unsandboxed),
            Err(RunnerError::MissingEntitlement { .. })
        ),
        "runner signed without com.apple.security.app-sandbox must fail with MissingEntitlement"
    );

    // 2. Default `stage_signed_copy` enables App Sandbox + Hypervisor with no broad file grants.
    let strict_signed = runner_dir.join("belljar-runner-strict");
    entitlement::stage_signed_copy(&raw, &strict_signed).expect("stage strict sandboxed runner");
    let strict_ent = Command::new("/usr/bin/codesign")
        .args(["-d", "--entitlements", ":-"])
        .arg(&strict_signed)
        .output()
        .expect("inspect strict entitlements");
    assert!(strict_ent.status.success());
    let strict_xml = String::from_utf8_lossy(&strict_ent.stdout);
    assert!(
        strict_xml.contains("com.apple.security.app-sandbox"),
        "default staging must include com.apple.security.app-sandbox:\n{strict_xml}"
    );
    assert!(
        strict_xml.contains("com.apple.security.hypervisor"),
        "default staging must include com.apple.security.hypervisor:\n{strict_xml}"
    );
    assert!(
        !strict_xml.contains("temporary-exception"),
        "default strict staging must not add filesystem exceptions:\n{strict_xml}"
    );
    let mut strict_platform =
        HelperPlatform::new(&strict_signed).expect("start strict sandboxed HelperPlatform");
    assert!(
        matches!(
            strict_platform
                .run(&World::new(belljar_testkit::READ_TREE.to_vec()).image(&secret_img)),
            Err(Error::ImageUnreadable { .. })
        ),
        "strict sandboxed runner must not read files in another directory"
    );
    drop(strict_platform);

    // 3. Scoped `SandboxGrants` allows reading `allowed_dir` while blocking `secret_dir` and writes.
    let scoped_signed = runner_dir.join("belljar-runner-scoped");
    let grants = SandboxGrants::new().read_only(&allowed_dir);
    entitlement::stage_signed_copy_with_grants(&raw, &scoped_signed, &grants)
        .expect("stage scoped sandboxed runner");

    let mut platform =
        HelperPlatform::new(&scoped_signed).expect("start scoped sandboxed HelperPlatform");

    // Allowed read-only image succeeds.
    let ok = platform
        .run(&World::new(belljar_testkit::READ_TREE.to_vec()).image(&allowed_img))
        .expect("run READ_TREE on granted read-only image");
    assert_eq!(ok.status, 0);
    assert!(
        String::from_utf8_lossy(&ok.output).contains("files=1"),
        "unexpected output: {}",
        String::from_utf8_lossy(&ok.output)
    );

    // Reading an ungranted image in another directory is blocked by macOS App Sandbox.
    assert!(
        matches!(
            platform.run(&World::new(belljar_testkit::READ_TREE.to_vec()).image(&secret_img)),
            Err(Error::ImageUnreadable { .. })
        ),
        "sandboxed runner must be denied access to ungranted secret_img"
    );

    // Writing a layer into either secret_dir or read-only allowed_dir is blocked by App Sandbox.
    let secret_layer = secret_dir.join("blocked.layer");
    assert!(
        matches!(
            platform.run(
                &World::new(belljar_testkit::READ_TREE.to_vec())
                    .image(&allowed_img)
                    .layer(&secret_layer)
            ),
            Err(Error::LayerUnwritable { .. })
        ),
        "sandboxed runner must be denied writes into ungranted secret_dir"
    );
    let ro_layer = allowed_dir.join("blocked.layer");
    assert!(
        matches!(
            platform.run(
                &World::new(belljar_testkit::READ_TREE.to_vec())
                    .image(&allowed_img)
                    .layer(&ro_layer)
            ),
            Err(Error::LayerUnwritable { .. })
        ),
        "sandboxed runner must be denied writes into read-only allowed_dir"
    );

    drop(platform);
    let _ = std::fs::remove_dir_all(&base);
}
