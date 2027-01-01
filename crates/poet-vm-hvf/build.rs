//! Builds the guest's sentry (`poet-vm-sentry`) for `aarch64-unknown-none-softfloat`, as a flat
//! binary the host maps at the sentry's base. Only the macOS Apple silicon build needs it;
//! elsewhere the binary is empty.
//!
//! Environment overrides:
//! - `POET_VM_SENTRY_BIN`: path to a prebuilt flat sentry binary (skips `rustup`/`ld.lld`).
//! - `POET_VM_SENTRY_SHA256`: optional lowercase hex SHA-256 verified against `POET_VM_SENTRY_BIN`.
//! - `POET_VM_SENTRY_TOOLCHAIN`: rustup toolchain used to build the sentry (default: `stable`).
//! - `POET_VM_LLD`: explicit path to `ld.lld` (otherwise searches `PATH` and Homebrew prefixes).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The instruction `start` must begin with: `isb`. The host assumes `start` is at 0x800.
const ISB: [u8; 4] = [0xdf, 0x3f, 0x03, 0xd5];
const START_OFFSET: usize = 0x800;
const GUEST_TARGET: &str = "aarch64-unknown-none-softfloat";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    for var in [
        "POET_VM_SENTRY_BIN",
        "POET_VM_SENTRY_SHA256",
        "POET_VM_SENTRY_TOOLCHAIN",
        "POET_VM_LLD",
        "PATH",
    ] {
        println!("cargo:rerun-if-env-changed={var}");
    }

    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dest = out.join("sentry.bin");
    let map = out.join("sentry.map");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let sentry = manifest.join("../poet-vm-sentry");

    // The sentry is built from its own sources and from every crate it links: a change to any of
    // them (including nested submodule directories) must rebuild it, or the guest runs old code.
    for watched in [
        sentry.join("src"),
        sentry.join("sentry.ld"),
        sentry.join("Cargo.toml"),
        sentry.join("Cargo.lock"),
        sentry.join(".cargo"),
        manifest.join("../poet-vm-linux/src"),
        manifest.join("../poet-vm-linux/Cargo.toml"),
        manifest.join("../poet-vm-ring/src"),
        manifest.join("../poet-vm-ring/Cargo.toml"),
        manifest.join("../poet-vm-image/src"),
        manifest.join("../poet-vm-image/Cargo.toml"),
    ] {
        watch_recursive(&watched);
    }

    let target = env::var("TARGET").unwrap_or_default();
    if target != "aarch64-apple-darwin" {
        fs::write(&dest, []).expect("write empty sentry");
        fs::write(&map, []).expect("write empty map");
        return;
    }

    if let Some(prebuilt) = env::var_os("POET_VM_SENTRY_BIN") {
        let prebuilt_path = PathBuf::from(prebuilt);
        println!("cargo:rerun-if-changed={}", prebuilt_path.display());
        let bytes = fs::read(&prebuilt_path).unwrap_or_else(|e| {
            panic!(
                "poet-vm-hvf: cannot read POET_VM_SENTRY_BIN '{}': {e}",
                prebuilt_path.display()
            )
        });
        verify_prebuilt_sha256(&bytes);
        verify_entry_instruction(&bytes, &prebuilt_path);
        fs::write(&dest, &bytes).expect("write prebuilt sentry");
        fs::write(&map, []).expect("write empty map for prebuilt sentry");
        return;
    }

    let binary = build_sentry(&sentry, &out, &map);
    let bytes = fs::read(&binary).unwrap_or_else(|e| {
        panic!(
            "poet-vm-hvf: cannot read built sentry '{}': {e}",
            binary.display()
        )
    });
    verify_entry_instruction(&bytes, &binary);
    fs::write(&dest, &bytes).expect("write the sentry");
}

fn watch_recursive(path: &Path) {
    println!("cargo:rerun-if-changed={}", path.display());
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let child = entry.path();
            if child.is_dir() {
                watch_recursive(&child);
            }
        }
    }
}

fn verify_entry_instruction(bytes: &[u8], source: &Path) {
    assert!(
        bytes.len() > START_OFFSET + 4 && bytes[START_OFFSET..START_OFFSET + 4] == ISB,
        "poet-vm-sentry ({}): `start` is not at {START_OFFSET:#x}; the host's entry offset is wrong",
        source.display()
    );
}

fn verify_prebuilt_sha256(bytes: &[u8]) {
    let Ok(expected) = env::var("POET_VM_SENTRY_SHA256") else {
        return;
    };
    let expected = expected.trim().to_ascii_lowercase();
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(bytes);
    let mut actual = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut actual, "{b:02x}");
    }
    assert_eq!(
        actual, expected,
        "poet-vm-hvf: POET_VM_SENTRY_BIN SHA-256 mismatch (expected {expected}, got {actual})"
    );
}

/// Runs cargo for the sentry with rustup's toolchain, which carries the guest target, and has the
/// linker write its map to `map`, which leaves the binary as it is.
fn build_sentry(sentry: &Path, out: &Path, map: &Path) -> PathBuf {
    let toolchain = env::var("POET_VM_SENTRY_TOOLCHAIN").unwrap_or_else(|_| "stable".to_string());
    let rustc = preflight_rustup_and_target(&toolchain);
    let lld = preflight_lld();
    let target_dir = out.join("sentry-target");

    // The outer build's flags and target would override the sentry's own linker script, so they
    // are not passed on. `--locked --offline` ensures builds from read-only Cargo Git checkouts
    // never mutate Cargo.lock or touch the network.
    let output = Command::new("rustup")
        .args([
            "run",
            &toolchain,
            "cargo",
            "rustc",
            "--release",
            "--locked",
            "--offline",
            "--target",
            GUEST_TARGET,
            "--target-dir",
        ])
        .arg(&target_dir)
        // The sentry's counts are kept when the host is a counts build.
        .args(counts_features())
        .arg("--")
        .arg(format!("-Clinker={}", lld.display()))
        .arg(format!("-Clink-arg=-Map={}", map.display()))
        .current_dir(sentry)
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET")
        .env("RUSTC", &rustc)
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env_remove("RUSTDOC")
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "poet-vm-hvf: failed to invoke rustup to build poet-vm-sentry ({e}).\n\
                 Install rustup and run:\n  \
                 rustup target add --toolchain {toolchain} {GUEST_TARGET}\n  \
                 brew install lld"
            )
        });

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        panic!(
            "poet-vm-hvf: building poet-vm-sentry for {GUEST_TARGET} failed (linker: {}).\n\
             Ensure prerequisites are installed:\n  \
             rustup target add --toolchain {toolchain} {GUEST_TARGET}\n  \
             brew install lld\n\
             Or supply a pinned sentry artifact with POET_VM_SENTRY_BIN.\n\
             --- compiler stderr ---\n{stderr}",
            lld.display()
        );
    }

    target_dir.join(format!("{GUEST_TARGET}/release/poet-vm-sentry"))
}

fn preflight_rustup_and_target(toolchain: &str) -> PathBuf {
    let rustc_out = Command::new("rustup")
        .args(["which", "--toolchain", toolchain, "rustc"])
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "poet-vm-hvf: `rustup` is required to build the guest sentry for {GUEST_TARGET} ({e}).\n\
                 Install rustup (https://rustup.rs) and run:\n  \
                 rustup toolchain install {toolchain}\n  \
                 rustup target add --toolchain {toolchain} {GUEST_TARGET}\n\
                 Or provide a pinned prebuilt sentry via POET_VM_SENTRY_BIN."
            )
        });
    if !rustc_out.status.success() {
        let stderr = String::from_utf8_lossy(&rustc_out.stderr);
        panic!(
            "poet-vm-hvf: rustup toolchain '{toolchain}' is not installed.\n\
             Run:\n  \
             rustup toolchain install {toolchain}\n  \
             rustup target add --toolchain {toolchain} {GUEST_TARGET}\n\
             (rustup stderr: {})",
            stderr.trim()
        );
    }
    let rustc = PathBuf::from(
        String::from_utf8(rustc_out.stdout)
            .expect("utf-8 rustc path")
            .trim(),
    );

    let targets_out = Command::new("rustup")
        .args(["target", "list", "--installed", "--toolchain", toolchain])
        .output()
        .unwrap_or_else(|e| panic!("poet-vm-hvf: cannot list rustup targets: {e}"));
    if !targets_out.status.success() {
        let stderr = String::from_utf8_lossy(&targets_out.stderr);
        panic!(
            "poet-vm-hvf: failed to list installed targets for toolchain '{toolchain}': {}",
            stderr.trim()
        );
    }
    let installed = String::from_utf8_lossy(&targets_out.stdout);
    if !installed.lines().any(|line| line.trim() == GUEST_TARGET) {
        panic!(
            "poet-vm-hvf: missing Rust target '{GUEST_TARGET}' for toolchain '{toolchain}'.\n\
             Install it with:\n  \
             rustup target add --toolchain {toolchain} {GUEST_TARGET}\n\
             Or provide a pinned prebuilt sentry via POET_VM_SENTRY_BIN."
        );
    }
    rustc
}

fn preflight_lld() -> PathBuf {
    if let Some(explicit) = env::var_os("POET_VM_LLD") {
        let path = PathBuf::from(explicit);
        if path.is_file() {
            return path;
        }
        panic!(
            "poet-vm-hvf: POET_VM_LLD points to '{}', which does not exist.\n\
             Install lld with `brew install lld` or point POET_VM_LLD to a valid ld.lld binary.",
            path.display()
        );
    }

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join("ld.lld");
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    for fallback in [
        "/opt/homebrew/opt/lld/bin/ld.lld",
        "/usr/local/opt/lld/bin/ld.lld",
        "/opt/homebrew/bin/ld.lld",
        "/usr/local/bin/ld.lld",
    ] {
        let candidate = PathBuf::from(fallback);
        if candidate.is_file() {
            return candidate;
        }
    }

    panic!(
        "poet-vm-hvf: LLVM linker `ld.lld` not found on PATH or standard Homebrew locations.\n\
         Install it with:\n  \
         brew install lld\n\
         If installed elsewhere, add its bin directory to PATH or set POET_VM_LLD=/path/to/ld.lld.\n\
         Alternatively, provide a pinned prebuilt sentry via POET_VM_SENTRY_BIN."
    );
}

/// `--features counts` when poet-vm-hvf is built with its `counts` feature, so the sentry keeps
/// its counts too; none otherwise.
fn counts_features() -> Vec<&'static str> {
    if env::var_os("CARGO_FEATURE_COUNTS").is_some() {
        vec!["--features", "counts"]
    } else {
        Vec::new()
    }
}
