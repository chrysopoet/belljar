//! The dependency rule of the architecture principles (ADR kftc and ADR hfk2), read from each
//! crate's manifest: the cores (`poet-vm`, `poet-vm-image`, `poet-vm-ring`) depend on nothing;
//! the layer, EROFS, FSEvents, and Linux answer crates depend only on `poet-vm-image`; the
//! Hypervisor.framework adapter depends on the core, answers, ring, image, and layer crates; the
//! helper runner depends on the core and HVF adapter; the testkit depends on the core and image
//! crate; the command depends on the core and adapter; the consumer has no normal dependencies;
//! and no manifest has any `ampoule`, `carboy`, or sibling `../../` path dependency.
//! Runs on every system.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

/// The workspace crates each crate may depend on in its normal `[dependencies]` sections, for any
/// system.
fn allowed(crate_name: &str) -> &'static [&'static str] {
    match crate_name {
        // The VM core depends on nothing.
        "poet-vm" => &[],
        // The image core depends on no workspace crate (optional `sha2` only).
        "poet-vm-image" => &[],
        // Host filesystem packing, mapping, and layer files depend on the image core alone.
        "poet-vm-layer" => &["poet-vm-image"],
        // EROFS export depends on the image core alone.
        "poet-vm-erofs" => &["poet-vm-image"],
        // macOS FSEvents journal adapter depends on the image core alone.
        "poet-vm-fsevents" => &["poet-vm-image"],
        // The guest syscall answers are no_std and read the image with `poet-vm-image` alone.
        "poet-vm-linux" => &["poet-vm-image"],
        // The ring's layout, shared by the sentry and the host, depends on nothing.
        "poet-vm-ring" => &[],
        // The adapter runs the answers in the guest and checks images and layers on the host.
        "poet-vm-hvf" => &[
            "poet-vm",
            "poet-vm-linux",
            "poet-vm-ring",
            "poet-vm-image",
            "poet-vm-layer",
        ],
        // The reusable out-of-process helper runner confines macOS hypervisor entitlements.
        "poet-vm-runner" => &["poet-vm", "poet-vm-hvf"],
        // Test doubles and guest programs for both VM and image contracts.
        "poet-vm-testkit" => &["poet-vm", "poet-vm-image"],
        // The command is an adapter that nothing depends on.
        "poet-vm-cli" => &["poet-vm", "poet-vm-hvf"],
        // The consumer has no normal dependencies.
        "poet-vm-consumer" => &[],
        // The guest's program: the answers, ring, and image core they link.
        "poet-vm-sentry" => &["poet-vm-linux", "poet-vm-ring", "poet-vm-image"],
        other => panic!("crate '{other}' has no dependency rule; add one with its ADR"),
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn crates_dir() -> PathBuf {
    repo_root().join("crates")
}

/// The names in a manifest's normal dependency sections, a section for one system included, and
/// not its dev-dependencies or build-dependencies.
fn normal_dependencies(manifest: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut in_normal = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_normal = line == "[dependencies]"
                || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
            continue;
        }
        let name = line.split(['=', '.', ' ']).next().unwrap_or("").trim();
        if in_normal && !name.is_empty() && !name.starts_with('#') {
            found.insert(name.to_string());
        }
    }
    found
}

/// Every dependency name declared in any dependency table (normal, dev, build, workspace).
fn all_dependencies(manifest: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut in_deps = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]"
                || line == "[dev-dependencies]"
                || line == "[build-dependencies]"
                || line == "[workspace.dependencies]"
                || (line.starts_with("[target.")
                    && (line.ends_with(".dependencies]")
                        || line.ends_with(".dev-dependencies]")
                        || line.ends_with(".build-dependencies]")));
            continue;
        }
        let name = line.split(['=', '.', ' ']).next().unwrap_or("").trim();
        if in_deps && !name.is_empty() && !name.starts_with('#') {
            found.insert(name.to_string());
        }
    }
    found
}

fn manifests() -> Vec<(String, String)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(crates_dir()).expect("read crates/") {
        let dir = entry.expect("crate directory").path();
        let Ok(manifest) = fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        found.push((
            dir.file_name().unwrap().to_string_lossy().into_owned(),
            manifest,
        ));
    }
    found
}

#[test]
fn every_crate_depends_only_on_its_allowed_crates() {
    let crates = manifests();
    for (name, manifest) in &crates {
        let products: BTreeSet<String> = normal_dependencies(manifest)
            .into_iter()
            .filter(|d| {
                d.starts_with("poet-vm") || d.starts_with("carboy") || d.starts_with("ampoule")
            })
            .collect();
        let expected: BTreeSet<String> = allowed(name).iter().map(|s| s.to_string()).collect();
        assert_eq!(
            products, expected,
            "{name} depends on crates its rule does not allow"
        );
    }
    assert_eq!(crates.len(), 13, "every crate in crates/ must have a rule");
}

#[test]
fn no_manifest_depends_on_ampoule_carboy_or_sibling_checkout_paths() {
    let root_manifest =
        fs::read_to_string(repo_root().join("Cargo.toml")).expect("root Cargo.toml");
    let mut all = manifests();
    all.push(("workspace".to_string(), root_manifest));
    for (name, manifest) in all {
        for dep in all_dependencies(&manifest) {
            assert!(
                !dep.starts_with("ampoule") && !dep.starts_with("carboy"),
                "{name} must not depend on external product crate '{dep}'"
            );
        }
        for line in manifest.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') {
                continue;
            }
            assert!(
                !trimmed.contains("path = \"../../"),
                "{name} must not rely on a sibling checkout path: {trimmed}"
            );
        }
    }
}

#[test]
fn image_core_depends_only_on_optional_sha2_and_avoids_unsafe() {
    let image_manifest =
        fs::read_to_string(crates_dir().join("poet-vm-image/Cargo.toml")).expect("poet-vm-image");
    let deps = normal_dependencies(&image_manifest);
    assert_eq!(
        deps,
        BTreeSet::from(["sha2".to_string()]),
        "poet-vm-image core may depend only on optional sha2"
    );
    for crate_name in ["poet-vm-image", "poet-vm-erofs"] {
        check_no_unsafe_in_src(&crates_dir().join(crate_name).join("src"));
    }
}

fn check_no_unsafe_in_src(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read src") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            check_no_unsafe_in_src(&path);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let source = fs::read_to_string(&path).expect("read rs");
            let code = source.split("#[cfg(test)]").next().unwrap_or(&source);
            assert!(
                !code.contains("unsafe "),
                "{} contains unsafe outside tests",
                path.display()
            );
        }
    }
}

#[test]
fn nothing_depends_on_the_command_and_the_consumer_has_no_dependencies() {
    for (name, manifest) in manifests() {
        let deps = normal_dependencies(&manifest);
        assert!(
            !deps.contains("poet-vm-cli"),
            "{name} depends on the command"
        );
        if name == "poet-vm-consumer" {
            assert!(deps.is_empty(), "the consumer has no normal dependencies");
        }
    }
}

#[test]
fn the_rule_reads_a_section_for_one_system() {
    let manifest = "[dependencies]\na = 1\n[target.'cfg(unix)'.dependencies]\nb = 1\n[dev-dependencies]\nc = 1\n";
    let found = normal_dependencies(manifest);
    assert!(found.contains("a") && found.contains("b") && !found.contains("c"));
}
