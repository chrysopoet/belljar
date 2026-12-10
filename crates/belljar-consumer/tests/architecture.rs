//! The dependency rule of the architecture principles, read from each crate's manifest: the core
//! depends on nothing, the sentry's answers on carboy's core alone, the platform adapter and the
//! testkit on the core (and the adapter on the answers it runs), the command on the core and the
//! adapter, and the consumer on nothing. Runs on every system.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

/// The product crates (belljar's and carboy's) each crate may depend on in its normal
/// `[dependencies]` sections, for any system.
fn allowed(crate_name: &str) -> &'static [&'static str] {
    match crate_name {
        // ADR 0001: the core depends on nothing.
        "belljar" => &[],
        // ADR 0007: the answers are no_std and read the image with carboy's core alone.
        "belljar-linux" => &["carboy"],
        // ADR 0021: the ring's layout, shared by the sentry and the host, depends on nothing.
        "belljar-ring" => &[],
        // The adapter runs the answers in the guest, and checks an image on the host.
        // ADR 0023: carboy's core for the layer's capacity and the image the layer is made over.
        "belljar-hvf" => &[
            "belljar",
            "belljar-linux",
            "belljar-ring",
            "carboy",
            "carboy-fs",
        ],
        "belljar-testkit" => &["belljar"],
        // The command is an adapter that nothing depends on.
        "belljar-cli" => &["belljar", "belljar-hvf"],
        "belljar-consumer" => &[],
        // The guest's program: the answers, and carboy's core they link.
        "belljar-sentry" => &["belljar-linux", "belljar-ring", "carboy"],
        other => panic!("crate '{other}' has no dependency rule; add one with its ADR"),
    }
}

fn crates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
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
            .filter(|d| d.starts_with("belljar") || d.starts_with("carboy"))
            .collect();
        let expected: BTreeSet<String> = allowed(name).iter().map(|s| s.to_string()).collect();
        assert_eq!(
            products, expected,
            "{name} depends on crates its rule does not allow"
        );
    }
    assert_eq!(crates.len(), 8, "every crate in crates/ must have a rule");
}

#[test]
fn nothing_depends_on_the_command_and_the_consumer_has_no_dependencies() {
    for (name, manifest) in manifests() {
        let deps = normal_dependencies(&manifest);
        assert!(
            !deps.contains("belljar-cli"),
            "{name} depends on the command"
        );
        if name == "belljar-consumer" {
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
