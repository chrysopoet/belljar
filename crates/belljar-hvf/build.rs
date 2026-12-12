//! Builds the guest's sentry (`belljar-sentry`) for `aarch64-unknown-none-softfloat`, as a flat binary the
//! host maps at the sentry's base. Only the macOS build needs it; elsewhere the binary is empty.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The instruction `start` must begin with: `isb`. The host assumes `start` is at 0x800.
const ISB: [u8; 4] = [0xdf, 0x3f, 0x03, 0xd5];
const START_OFFSET: usize = 0x800;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dest = out.join("sentry.bin");
    let map = out.join("sentry.map");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let sentry = manifest.join("../belljar-sentry");
    // The sentry is built from its own sources and from every crate it links: a change to any of
    // them must rebuild it, or the guest runs old code.
    for watched in [
        sentry.join("src"),
        sentry.join("sentry.ld"),
        sentry.join("Cargo.toml"),
        sentry.join(".cargo"),
        manifest.join("../belljar-linux/src"),
        manifest.join("../belljar-linux/Cargo.toml"),
        manifest.join("../belljar-ring/src"),
        manifest.join("../belljar-ring/Cargo.toml"),
        manifest.join("../../../../carboy/src/crates/carboy/src"),
        manifest.join("../../../../carboy/src/crates/carboy/Cargo.toml"),
    ] {
        println!("cargo:rerun-if-changed={}", watched.display());
    }

    let target = env::var("TARGET").unwrap_or_default();
    if target != "aarch64-apple-darwin" {
        fs::write(&dest, []).expect("write empty sentry");
        fs::write(&map, []).expect("write empty map");
        return;
    }
    let binary = build_sentry(&sentry, &out, &map);
    let bytes = fs::read(&binary).expect("read the sentry");
    assert!(
        bytes.len() > START_OFFSET + 4 && bytes[START_OFFSET..START_OFFSET + 4] == ISB,
        "belljar-sentry: `start` is not at {START_OFFSET:#x}; the host's entry offset is wrong"
    );
    fs::write(&dest, &bytes).expect("write the sentry");
}

/// Runs cargo for the sentry with rustup's toolchain, which carries the guest target, and has the
/// linker write its map to `map`, which leaves the binary as it is (ADR 0070). Gives the path of
/// the flat binary.
fn build_sentry(sentry: &Path, out: &Path, map: &Path) -> PathBuf {
    let target_dir = out.join("sentry-target");
    // rustup's toolchain has `aarch64-unknown-none-softfloat`; a cargo from another install may not.
    // The outer build's flags and target would override the sentry's own linker script, so they
    // are not passed on.
    let status = Command::new("rustup")
        .args([
            "run",
            "stable",
            "cargo",
            "rustc",
            "--release",
            "--target",
            "aarch64-unknown-none-softfloat",
            "--target-dir",
        ])
        .arg(&target_dir)
        // The sentry's counts (ADR 0075) are kept when the host is a profile build.
        .args(profile_features())
        .arg("--")
        .arg(format!("-Clink-arg=-Map={}", map.display()))
        .current_dir(sentry)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .env("RUSTC", rustup_rustc())
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTDOC")
        .status()
        .unwrap_or_else(|e| {
            panic!(
                "cannot run rustup to build the sentry ({e}). Install rustup and the target: \
                 `rustup target add aarch64-unknown-none-softfloat`"
            )
        });
    assert!(
        status.success(),
        "building the sentry failed. Check that `rustup target add aarch64-unknown-none-softfloat` was run"
    );
    target_dir.join("aarch64-unknown-none-softfloat/release/belljar-sentry")
}

/// `--features profile` when belljar-hvf is built with its `profile` feature, so the sentry keeps
/// its counts too (ADR 0075); none otherwise.
fn profile_features() -> Vec<&'static str> {
    if env::var_os("CARGO_FEATURE_PROFILE").is_some() {
        vec!["--features", "profile"]
    } else {
        Vec::new()
    }
}

/// The `rustc` of rustup's stable toolchain, which carries the guest target. A `cargo` or `rustc`
/// found first on the path (such as Homebrew's) may not, so the sentry's build names this one.
fn rustup_rustc() -> PathBuf {
    let out = Command::new("rustup")
        .args(["which", "--toolchain", "stable", "rustc"])
        .output()
        .expect("cannot run rustup to find its rustc");
    assert!(out.status.success(), "rustup which rustc failed");
    PathBuf::from(String::from_utf8(out.stdout).expect("utf-8 path").trim())
}
