//! The guest program runs to exit_group under the sentry. Needs Hypervisor.framework, so it runs
//! on the developer's Mac only (the local 5-minute group); the binary is copied and signed ad hoc
//! with the hypervisor entitlement, as the specs do.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::process::Command;

fn field(json: &str, name: &str) -> f64 {
    let key = format!("\"{name}\": ");
    let at = json.find(&key).unwrap() + key.len();
    json[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect::<String>()
        .parse()
        .unwrap()
}

#[test]
fn the_program_runs_under_the_sentry() {
    let dir = std::env::temp_dir().join(format!("belljar-spike-1-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let bin = dir.join("spike-1");
    std::fs::copy(env!("CARGO_BIN_EXE_spike-1"), &bin).unwrap();
    let entitlements = concat!(env!("CARGO_MANIFEST_DIR"), "/entitlements.plist");
    let signed = Command::new("codesign")
        .args(["-s", "-", "-f", "--entitlements", entitlements])
        .arg(&bin)
        .status()
        .unwrap();
    assert!(signed.success());

    let out = Command::new(&bin).arg("run").output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json = String::from_utf8(out.stdout).unwrap();
    // getpid never leaves the guest: the exits are the getppid calls, the write and exit_group.
    assert_eq!(field(&json, "exits"), 100_002.0);
    assert_eq!(field(&json, "status"), 0.0);
    let getpid = field(&json, "getpid_ns");
    assert!(getpid > 0.0 && getpid < 6_400.0, "{getpid}");
    assert!(field(&json, "getppid_ns") > getpid);
}
