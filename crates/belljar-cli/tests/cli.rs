//! The command, as a person or a script runs it: its output, its errors and their codes, its exit
//! codes, and its `--json` shape checked against `schema`. macOS on Apple silicon, because a run
//! needs the hypervisor; the binary is run through the signing script, as cargo runs tests.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::process::{Command, Output};

fn belljar(args: &[&str]) -> Output {
    belljar_in(None, args)
}

/// Runs the signed command, in `dir` when one is given.
fn belljar_in(dir: Option<&std::path::Path>, args: &[&str]) -> Output {
    // Signed once for this test process: the tests run in parallel, and signing the binary again
    // while another test runs it makes that run fail.
    static SIGNED: std::sync::Once = std::sync::Once::new();
    let bin = env!("CARGO_BIN_EXE_belljar");
    SIGNED.call_once(|| {
        let entitlements = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.cargo/hypervisor.entitlements"
        );
        let status = Command::new("codesign")
            .args(["-s", "-", "-f", "--entitlements", entitlements, bin])
            .output()
            .expect("codesign runs");
        assert!(status.status.success(), "codesign the belljar binary");
    });
    let mut command = Command::new(bin);
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command.args(args).output().expect("belljar runs")
}

/// The golden path of the main README, as written: `run --image tree.img -- ./read_tree`, from
/// the folder that holds both. Its output is the program's; its status is 0.
#[test]
fn the_golden_path_of_the_readme_runs() {
    let dir = scratch("golden-path");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(dir.join("tree.img"), carboy_testkit::image_of(&tree, 1)).expect("image");
    std::fs::write(dir.join("read_tree"), belljar_testkit::READ_TREE).expect("program");
    let out = belljar_in(
        Some(&dir),
        &["run", "--image", "tree.img", "--", "./read_tree"],
    );
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("files=1") && text.contains("bytes=6"),
        "{text}"
    );
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-cli-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    dir
}

fn image_with_readme() -> PathBuf {
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = scratch("image").join("tree.img");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

fn program(bytes: &[u8], name: &str) -> PathBuf {
    // Its own folder: tests run in parallel, and one must not overwrite a program another runs.
    let path = scratch(&format!("program-{name}")).join(name);
    std::fs::write(&path, bytes).expect("write program");
    path
}

fn stderr_json(out: &Output) -> serde_json::Value {
    let text = String::from_utf8_lossy(&out.stderr);
    serde_json::from_str(text.trim()).unwrap_or_else(|e| panic!("stderr is JSON ({e}): {text:?}"))
}

#[test]
fn help_and_version_exit_0() {
    let out = belljar(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("belljar run --image PATH"));
    let out = belljar(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn schema_is_json_and_describes_the_run_output() {
    let out = belljar(&["schema"]);
    assert_eq!(out.status.code(), Some(0));
    let schema: serde_json::Value = serde_json::from_slice(&out.stdout).expect("schema is JSON");
    let required = &schema["outputs"]["run"]["required"];
    for key in [
        "status",
        "output",
        "output_len",
        "exits",
        "reads",
        "elapsed_ticks",
        "frequency_hz",
    ] {
        assert!(
            required.as_array().unwrap().iter().any(|k| k == key),
            "{key} is required"
        );
    }
    assert!(
        schema["errors"]["properties"]["code"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "unknown_call")
    );
}

#[test]
fn a_run_without_an_image_is_a_usage_error_with_a_json_code() {
    let out = belljar(&["run", "--json", "--", "/bin/true"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "usage");
}

#[test]
fn a_missing_image_is_refused_with_its_code_and_exit_2() {
    let program = program(belljar_testkit::EXIT_STATUS, "exit.elf");
    let out = belljar(&[
        "run",
        "--json",
        "--image",
        "/nonexistent/none.img",
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "image_unreadable");
}

#[test]
fn a_program_runs_and_its_output_and_status_come_back() {
    let image = image_with_readme();
    let program = program(belljar_testkit::EXIT_STATUS, "exit.elf");
    let out = belljar(&[
        "run",
        "--image",
        image.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        out.stdout, b"exiting\n",
        "stdout carries the program's output only"
    );
    assert!(String::from_utf8_lossy(&out.stderr).contains("status 42"));
}

#[test]
fn json_output_matches_the_schema_it_names() {
    let image = image_with_readme();
    let program = program(belljar_testkit::EXIT_STATUS, "exit.elf");
    let out = belljar(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
    assert_eq!(v["status"], 42);
    assert_eq!(v["output"], "exiting\n");
    assert_eq!(v["output_len"], 8);
    for key in ["entries", "misses", "incomplete"] {
        assert!(v["reads"].get(key).is_some(), "reads.{key}");
    }
    assert!(v["elapsed_ticks"].is_u64() && v["frequency_hz"].as_u64().unwrap() > 0);
}

#[test]
fn a_call_belljar_does_not_answer_is_a_failed_run_with_exit_1() {
    let image = image_with_readme();
    let program = program(belljar_testkit::UNKNOWN_CALL, "unknown.elf");
    let out = belljar(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(1));
    let e = stderr_json(&out);
    assert_eq!(e["code"], "unknown_call");
    assert!(e["message"].as_str().unwrap().contains("1000"));
}

#[test]
fn a_program_that_is_not_an_executable_is_refused_with_exit_2() {
    let image = image_with_readme();
    let not_a_program = program(b"#!/bin/sh\n", "script.sh");
    let out = belljar(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--",
        not_a_program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "not_aarch64_program");
}

#[test]
fn the_schema_is_the_reviewed_snapshot() {
    let out = belljar(&["schema"]);
    assert_eq!(out.status.code(), Some(0));
    let snapshot = include_str!("snapshots/schema.json");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end(),
        snapshot.trim_end(),
        "the interface changed: update tests/snapshots/schema.json in the same change"
    );
}

/// ADR 0023: with `--layer`, the program's writes go to a new layer file, and the JSON output
/// counts the spills.
#[test]
fn a_run_with_a_layer_writes_the_layer_file() {
    let image = image_with_readme();
    let program = program(belljar_testkit::WRITE_TREE, "write_tree.elf");
    let layer = scratch("layer").join("run.layer");
    let _ = std::fs::remove_file(&layer);
    let out = belljar(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--layer",
        layer.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("one JSON object");
    assert_eq!(v["status"], 0, "{}", v["output"]);
    assert_eq!(v["spills"], 0);
    assert_eq!(v["spilled_bytes"], 0);
    assert!(layer.exists(), "the layer file is written");
}

#[test]
fn a_layer_flag_without_a_path_is_a_usage_error() {
    let out = belljar(&["run", "--json", "--image", "x.img", "--layer"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "usage");
}

/// Every command takes `--help` and `-h`, before or after its own arguments, and the help is the
/// root help, exit 0; a `--help` after the program's `--` belongs to the program (general 0005).
#[test]
fn every_command_takes_help_and_a_help_after_the_separator_is_the_programs() {
    for args in [
        vec!["run", "--help"],
        vec!["run", "-h"],
        vec!["schema", "--help"],
        vec!["run", "--image", "x.img", "--help"],
    ] {
        let out = belljar(&args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("Usage:"), "{args:?} gave {text}");
    }
    // After `--`, the flag is the program's: the run is refused for the missing image, not helped.
    let out = belljar(&["run", "--", "prog", "--help"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Usage:"));
}
