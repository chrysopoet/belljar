//! The command, as a person or a script runs it: its output, its errors and their codes, its exit
//! codes, and its `--json` shape checked against `schema`. The tests that need no hypervisor (help,
//! version, usage, the schema) run on every system; a run needs the hypervisor, so those tests are
//! macOS on Apple silicon only, and the binary is signed first, as cargo runs tests.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::path::PathBuf;
use std::process::{Command, Output};

fn poet_vm(args: &[&str]) -> Output {
    poet_vm_in(None, args)
}

/// Runs the signed command, in `dir` when one is given.
fn poet_vm_in(dir: Option<&std::path::Path>, args: &[&str]) -> Output {
    let mut command = Command::new(signed());
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command.args(args).output().expect("poet-vm runs")
}

/// The command's binary, signed for the hypervisor on macOS.
fn signed() -> &'static str {
    // Signed once for this test process: the tests run in parallel, and signing the binary again
    // while another test runs it makes that run fail.
    #[cfg(target_os = "macos")]
    static SIGNED: std::sync::Once = std::sync::Once::new();
    let bin = env!("CARGO_BIN_EXE_poet-vm");
    #[cfg(target_os = "macos")]
    SIGNED.call_once(|| {
        let entitlements = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../.cargo/hypervisor.entitlements"
        );
        let status = Command::new("codesign")
            .args(["-s", "-", "-f", "--entitlements", entitlements, bin])
            .output()
            .expect("codesign runs");
        assert!(status.status.success(), "codesign the poet-vm binary");
    });
    bin
}

/// The golden path of the main README, as written: `run --image tree.img -- ./read_tree`, from
/// the folder that holds both. Its output is the program's; its status is 0.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn the_golden_path_of_the_readme_runs() {
    let dir = scratch("golden-path");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(
        dir.join("tree.img"),
        poet_vm_testkit::image::image_of(&tree, 1),
    )
    .expect("image");
    std::fs::write(dir.join("read_tree"), poet_vm_testkit::READ_TREE).expect("program");
    let out = poet_vm_in(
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

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn scratch(name: &str) -> PathBuf {
    poet_vm_testkit::scratch_dir("poet-vm-cli", name)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn image_with_readme() -> PathBuf {
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = scratch("image").join("tree.img");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn program(bytes: &[u8], name: &str) -> PathBuf {
    // Two tests can run different instances of the same program in parallel.
    let path = scratch(&format!("program-{name}")).join(name);
    std::fs::write(&path, bytes).expect("write program");
    path
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[test]
fn parallel_readers_get_complete_private_images_and_programs() {
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let expected = poet_vm_testkit::image::image_of(&tree, 1);
    let start = std::sync::Barrier::new(8);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let image = image_with_readme();
                    let exe = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
                    assert_eq!(std::fs::read(&image).unwrap(), expected);
                    assert_eq!(std::fs::read(&exe).unwrap(), poet_vm_testkit::EXIT_STATUS);
                    [image, exe]
                })
            })
            .collect();
        let mut paths = std::collections::BTreeSet::new();
        for worker in workers {
            for path in worker.join().unwrap() {
                assert!(paths.insert(path));
            }
        }
        for path in paths {
            std::fs::remove_file(&path).unwrap();
            std::fs::remove_dir(path.parent().unwrap()).unwrap();
        }
    });
}

/// The error on standard error, as JSON, checked against the schema's `errors`.
fn stderr_json(out: &Output) -> serde_json::Value {
    let text = String::from_utf8_lossy(&out.stderr);
    let value = serde_json::from_str(text.trim())
        .unwrap_or_else(|e| panic!("stderr is JSON ({e}): {text:?}"));
    check_against("errors", &value);
    value
}

/// The `run --json` outcome on standard output, checked against the schema's `outputs.run`.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn stdout_json(out: &Output) -> serde_json::Value {
    let value = serde_json::from_slice(&out.stdout).expect("one JSON object");
    check_against("run", &value);
    value
}

/// The part of the schema `poet-vm schema` prints for `part`: `run` (the `--json` outcome) or
/// `errors`, as its own JSON Schema document.
fn schema_part(part: &str) -> serde_json::Value {
    let out = poet_vm(&["schema"]);
    assert_eq!(out.status.code(), Some(0));
    let mut schema: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("schema is JSON");
    let mut one = match part {
        "run" | "run_details" | "preflight" | "snapshot" => schema["outputs"][part].take(),
        other => schema[other].take(),
    };
    assert!(one.is_object(), "the schema has a part `{part}`");
    one["$schema"] = schema["$schema"].clone();
    one
}

/// Fails unless `value` is valid against the schema's `part`, naming each error.
fn check_against(part: &str, value: &serde_json::Value) {
    let validator = jsonschema::validator_for(&schema_part(part)).expect("a valid schema");
    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|e| format!("{} at {}", e, e.instance_path()))
        .collect();
    assert!(
        errors.is_empty(),
        "not a valid `{part}`: {errors:?}\n{value}"
    );
}

#[test]
fn help_and_version_exit_0() {
    let out = poet_vm(&["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("poet-vm run --image PATH"));
    let out = poet_vm(&["--version"]);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn schema_is_json_and_describes_the_run_output() {
    let out = poet_vm(&["schema"]);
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
    let out = poet_vm(&["run", "--json", "--", "/bin/true"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "usage");
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_missing_image_is_refused_with_its_code_and_exit_2() {
    let program = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
    let out = poet_vm(&[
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
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_program_runs_and_its_output_and_status_come_back() {
    let image = image_with_readme();
    let program = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
    let out = poet_vm(&[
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
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn json_output_matches_the_schema_it_names() {
    let image = image_with_readme();
    let program = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let v = stdout_json(&out);
    assert_eq!(v["status"], 42);
    assert_eq!(v["output"], "exiting\n");
    assert_eq!(v["output_len"], 8);
    let detailed = poet_vm(&[
        "run",
        "--json-details",
        "--image",
        image.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(detailed.status.code(), Some(0));
    let details: serde_json::Value = serde_json::from_slice(&detailed.stdout).unwrap();
    check_against("run_details", &details);
    assert_eq!(details["run"]["status"], 42);
    assert_eq!(details["guest_success"], false);
    assert_eq!(details["output_lossy"], false);
    for key in ["entries", "misses", "incomplete"] {
        assert!(v["reads"].get(key).is_some(), "reads.{key}");
    }
    assert!(v["elapsed_ticks"].is_u64() && v["frequency_hz"].as_u64().unwrap() > 0);
    // The sentry's counts are printed by a counts build only, and the schema allows them.
    if cfg!(feature = "counts") {
        assert!(
            v["counts"]["faults"].is_u64(),
            "a counts build prints its counts"
        );
    } else {
        assert!(v.get("counts").is_none(), "a normal build prints no counts");
    }
    check_against("run", &v);
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_call_poet_vm_does_not_answer_is_a_failed_run_with_exit_1() {
    let image = image_with_readme();
    let program = program(poet_vm_testkit::UNKNOWN_CALL, "unknown.elf");
    let out = poet_vm(&[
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
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_program_that_is_not_an_executable_is_refused_with_exit_2() {
    let image = image_with_readme();
    let not_a_program = program(b"#!/bin/sh\n", "script.sh");
    let out = poet_vm(&[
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
    let out = poet_vm(&["schema"]);
    assert_eq!(out.status.code(), Some(0));
    let snapshot = include_str!("snapshots/schema.json");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end(),
        snapshot.trim_end(),
        "the interface changed: update tests/snapshots/schema.json in the same change"
    );
}

/// With `--layer`, the program's writes go to a new layer file, and the JSON output
/// counts the spills.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_run_with_a_layer_writes_the_layer_file() {
    let image = image_with_readme();
    let program = program(poet_vm_testkit::WRITE_TREE, "write_tree.elf");
    let layer = scratch("layer").join("run.layer");
    let _ = std::fs::remove_file(&layer);
    let out = poet_vm(&[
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
    let v = stdout_json(&out);
    assert_eq!(v["status"], 0, "{}", v["output"]);
    assert_eq!(v["spills"], 0);
    assert_eq!(v["spilled_bytes"], 0);
    assert!(layer.exists(), "the layer file is written");
}

/// With `--resume-layer`, a run goes on from an earlier run's layer and reads its writes; a
/// layer to go on from that is not there is `layer_refused`, exit 2; both layer flags are usage.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_run_goes_on_from_an_earlier_layer_with_resume_layer() {
    let image = image_with_readme();
    let writer = program(poet_vm_testkit::WRITE_TREE, "write_tree.elf");
    let cat = program(poet_vm_testkit::CAT, "cat.elf");
    let dir = scratch("resume-layer");
    let layer = dir.join("run.layer");
    let _ = std::fs::remove_file(&layer);
    let (image, layer_s) = (image.to_str().unwrap(), layer.to_str().unwrap());
    let out = poet_vm(&[
        "run",
        "--image",
        image,
        "--layer",
        layer_s,
        "--",
        writer.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image,
        "--resume-layer",
        layer_s,
        "--",
        cat.to_str().unwrap(),
        "out/greeting.txt",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = stdout_json(&out);
    assert_eq!(v["output"], "hello, layer\nagain\n");
    let prior = std::fs::read(&layer).unwrap();
    let fault = program(poet_vm_testkit::FAULT, "resume_fault.elf");
    let failed = poet_vm(&[
        "run",
        "--image",
        image,
        "--resume-layer",
        layer_s,
        "--",
        fault.to_str().unwrap(),
    ]);
    assert_eq!(failed.status.code(), Some(1));
    assert_eq!(std::fs::read(&layer).unwrap(), prior);
    let missing = dir.join("missing.layer");
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image,
        "--resume-layer",
        missing.to_str().unwrap(),
        "--",
        cat.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    let e = stderr_json(&out);
    assert_eq!(e["code"], "layer_refused");
    assert!(!missing.exists());
}

#[test]
fn both_layer_flags_are_a_usage_error() {
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        "x.img",
        "--layer",
        "a",
        "--resume-layer",
        "b",
        "--",
        "p",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "usage");
}

#[test]
fn a_layer_flag_without_a_path_is_a_usage_error() {
    let out = poet_vm(&["run", "--json", "--image", "x.img", "--layer"]);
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
        let out = poet_vm(&args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("Usage:"), "{args:?} gave {text}");
    }
    // After `--`, the flag is the program's: the run is refused for the missing image, not helped.
    let out = poet_vm(&["run", "--", "prog", "--help"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&out.stdout).contains("Usage:"));
}

/// `--version` and `-V` answer for every command too, before the program's `--`.
#[test]
fn every_command_takes_version() {
    for args in [vec!["run", "--version"], vec!["schema", "-V"], vec!["-V"]] {
        let out = poet_vm(&args);
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(
            String::from_utf8_lossy(&out.stdout).starts_with("poet-vm "),
            "{args:?}"
        );
    }
}

/// `schema` takes no argument: an extra one is a usage error, in JSON with `--json`.
#[test]
fn schema_refuses_an_argument() {
    let out = poet_vm(&["schema", "--json", "extra"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "usage");
}

/// A program file that is not there is its own error, and the request's fault (exit 2).
#[test]
fn a_missing_program_is_refused_with_its_own_code() {
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        "x.img",
        "--",
        "/nonexistent/none",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "program_unreadable");
}

/// A layer file that is there is refused, and left as it was.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_layer_that_exists_is_refused_and_not_truncated() {
    let image = image_with_readme();
    let program = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
    let layer = scratch("layer-exists").join("run.layer");
    std::fs::write(&layer, b"keep me").unwrap();
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--layer",
        layer.to_str().unwrap(),
        "--",
        program.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "layer_exists");
    assert_eq!(std::fs::read(&layer).unwrap(), b"keep me");
}

/// A closed standard output is exit 141, not a panic.
#[test]
#[cfg(unix)]
fn a_closed_output_is_exit_141() {
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_poet-vm"))
        .arg("schema")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let status = child.wait().unwrap();
    // The write may land before the reader closes: both a clean exit and 141 are right, a panic is not.
    assert!(matches!(status.code(), Some(0) | Some(141)), "{status:?}");
}

/// The validator is a real check: an outcome without its status, one with a key the
/// schema does not name, and an error with a code the schema does not list are refused.
#[test]
fn the_schema_refuses_what_the_command_never_prints() {
    let run = jsonschema::validator_for(&schema_part("run")).expect("a valid schema");
    let errors = jsonschema::validator_for(&schema_part("errors")).expect("a valid schema");
    let outcome = serde_json::json!({
        "status": 0, "output": "", "output_len": 0, "exits": 1,
        "reads": {"entries": 0, "misses": 0, "incomplete": false},
        "elapsed_ticks": 1, "frequency_hz": 24000000, "spills": 0, "spilled_bytes": 0,
        "peak_memory_bytes": 4194304
    });
    assert!(
        run.is_valid(&outcome),
        "the outcome the command prints is valid"
    );
    let mut missing = outcome.clone();
    missing.as_object_mut().unwrap().remove("status");
    assert!(!run.is_valid(&missing), "an outcome without its status");
    let mut extra = outcome.clone();
    extra["unnamed"] = serde_json::json!(1);
    assert!(
        !run.is_valid(&extra),
        "an outcome with a key the schema does not name"
    );
    let mut extra_read = outcome;
    extra_read["reads"]["unnamed"] = serde_json::json!(1);
    assert!(
        !run.is_valid(&extra_read),
        "a read set with a key the schema does not name"
    );
    assert!(errors.is_valid(&serde_json::json!({"code": "usage", "message": "m"})));
    assert!(!errors.is_valid(&serde_json::json!({"code": "no_such_code", "message": "m"})));
    assert!(!errors.is_valid(&serde_json::json!({"code": "usage", "message": "m", "more": 1})));
}

/// Ctrl-C during a run is exit 130 with the code `cancelled`, and leaves no layer
/// file. The program never ends on its own; the layer file is made before it starts, so once the
/// file is there the signal meets a running world.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn ctrl_c_is_exit_130_and_leaves_no_layer() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    let image = image_with_readme();
    let program = program(poet_vm_testkit::FOREVER, "forever.elf");
    for (json, mode) in [(true, "spin"), (false, "threads")] {
        let layer = scratch(&format!("cancel-{mode}")).join("run.layer");
        let _ = std::fs::remove_file(&layer);
        let mut args = vec!["run"];
        if json {
            args.push("--json");
        }
        let (image, layer_arg) = (image.to_str().unwrap(), layer.to_str().unwrap());
        args.extend(["--image", image, "--layer", layer_arg, "--"]);
        args.extend([program.to_str().unwrap(), mode]);
        let child = Command::new(signed())
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("poet-vm starts");
        let start = Instant::now();
        while !layer.exists() {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "the run never made its layer"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        // SAFETY: a signal to the child this test started.
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
        let out = child.wait_with_output().expect("poet-vm ends");
        assert_eq!(out.status.code(), Some(130), "{out:?}");
        assert!(out.stdout.is_empty(), "a cancelled run prints no result");
        if json {
            assert_eq!(stderr_json(&out)["code"], "cancelled");
        } else {
            // The exit code is the identity; the message is one line for a person.
            let text = String::from_utf8_lossy(&out.stderr);
            assert!(
                text.starts_with("poet-vm: ") && text.trim().lines().count() == 1,
                "{text}"
            );
        }
        assert!(!layer.exists(), "a cancelled run leaves no layer file");
    }
}

/// An image refreshed from `base.img` keeps its unchanged files in it (ADR kpw8): `run --base`
/// reads the image over its base, and without `--base` the image is refused with its own code.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_run_over_an_image_and_its_base_with_base_and_refused_without() {
    use poet_vm_image::build::{Previous, Refresh};
    let dir = scratch("base");
    let mut first = poet_vm_testkit::image::FakeTree::new();
    first
        .file(b"README.md", b"hello\n")
        .file(b"big.bin", &[7u8; 64 << 10]);
    let base_bytes = poet_vm_testkit::image::image_of(&first, 1);
    let base = dir.join("base.img");
    std::fs::write(&base, &base_bytes).unwrap();
    let mut next = first.clone();
    next.file(b"README.md", b"changed\n");
    let sink = poet_vm_testkit::image::MemSink::new();
    let previous = poet_vm_image::Image::open(&base_bytes).unwrap();
    let done = poet_vm_image::build::refresh_with(
        Previous {
            image: &previous,
            written: (i64::MAX / 2, 0),
        },
        &next,
        &sink,
        1,
    )
    .unwrap();
    assert!(matches!(done, Refresh::Made(ref m) if m.base.is_some()));
    let image = dir.join("over.img");
    std::fs::write(&image, sink.into_bytes()).unwrap();
    let cat = program(poet_vm_testkit::CAT, "cat.elf");
    let out = poet_vm(&[
        "run",
        "--image",
        image.to_str().unwrap(),
        "--base",
        base.to_str().unwrap(),
        "--",
        cat.to_str().unwrap(),
        "/README.md",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"changed\n");
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--",
        cat.to_str().unwrap(),
        "/README.md",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "image_base_mismatch");
}

/// An image that places a toolchain image at a path keeps its files' bytes there (ADR kpw8):
/// `run --shared`, repeated in the image's order, reads it with its shared images, and without
/// them the image is refused with its own code.
#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn a_run_with_shared_images_with_shared_and_refused_without() {
    use poet_vm_image::place::{ImageSource, Placed};
    let dir = scratch("shared");
    let mut root = poet_vm_testkit::image::FakeTree::new();
    root.file(b"etc/hostname", b"world\n");
    let mut pack = poet_vm_testkit::image::FakeTree::new();
    pack.file(b"big.bin", &[7u8; 64 << 10])
        .file(b"VERSION", b"1.0\n");
    let (root_bytes, pack_bytes) = (
        poet_vm_testkit::image::image_of(&root, 1),
        poet_vm_testkit::image::image_of(&pack, 1),
    );
    let (root_path, pack_path) = (dir.join("root.img"), dir.join("pack.img"));
    std::fs::write(&root_path, &root_bytes).unwrap();
    std::fs::write(&pack_path, &pack_bytes).unwrap();
    let (root_image, pack_image) = (
        poet_vm_image::Image::open(&root_bytes).unwrap(),
        poet_vm_image::Image::open(&pack_bytes).unwrap(),
    );
    let (root_source, pack_source) = (
        ImageSource::new(&root_image, 0),
        ImageSource::new(&pack_image, 1),
    );
    let placed = Placed::new(&root_source)
        .at(b"toolchains/pack", &pack_source)
        .unwrap();
    let sink = poet_vm_testkit::image::MemSink::new();
    poet_vm_image::build::snapshot_shared(&placed, &[root_image, pack_image], &sink, 1).unwrap();
    let image = dir.join("world.img");
    std::fs::write(&image, sink.into_bytes()).unwrap();
    let cat = program(poet_vm_testkit::CAT, "cat.elf");
    let out = poet_vm(&[
        "run",
        "--image",
        image.to_str().unwrap(),
        "--shared",
        root_path.to_str().unwrap(),
        "--shared",
        pack_path.to_str().unwrap(),
        "--",
        cat.to_str().unwrap(),
        "/toolchains/pack/VERSION",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"1.0\n");
    let out = poet_vm(&[
        "run",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--shared",
        root_path.to_str().unwrap(),
        "--",
        cat.to_str().unwrap(),
        "/etc/hostname",
    ]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(stderr_json(&out)["code"], "image_shared_mismatch");
}

#[test]
fn preflight_needs_no_image_and_does_not_run_the_guest() {
    let out = poet_vm(&["preflight", "--json"]);
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        assert!(out.status.success(), "{out:?}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        check_against("preflight", &report);
        assert_eq!(report["program_checked"], false);
        let fault = program(poet_vm_testkit::FAULT, "probe.elf");
        let valid = poet_vm(&["preflight", "--json", "--", fault.to_str().unwrap()]);
        let report: serde_json::Value = serde_json::from_slice(&valid.stdout).unwrap();
        check_against("preflight", &report);
        assert_eq!(report["program_checked"], true);
        let invalid = poet_vm(&["preflight", "--json", "--", signed()]);
        assert_eq!(invalid.status.code(), Some(2));
        assert!(
            stderr_json(&invalid)["message"]
                .as_str()
                .unwrap()
                .contains("ELF")
        );
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    assert_eq!(stderr_json(&out)["code"], "no_platform");
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn documented_status_and_layer_scripts_run() {
    let demo = scratch("documented-scripts");
    let programs = demo.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    std::fs::copy(image_with_readme(), demo.join("project.img")).unwrap();
    for (name, bytes) in [
        ("cat.elf", poet_vm_testkit::CAT),
        ("write_tree.elf", poet_vm_testkit::WRITE_TREE),
        ("exit_status.elf", poet_vm_testkit::EXIT_STATUS),
    ] {
        std::fs::write(programs.join(name), bytes).unwrap();
    }
    let _ = std::fs::remove_file(demo.join("run.layer"));
    for doc in [
        include_str!("../../../README.md"),
        include_str!("../README.md"),
    ] {
        let script = doc
            .split("```sh\n")
            .skip(1)
            .filter_map(|s| s.split_once("```"))
            .map(|(s, _)| s)
            .find(|s| s.contains("POET_VM:-"))
            .unwrap();
        let result = Command::new("sh")
            .args(["-ec", script])
            .env("demo", &demo)
            .env("POET_VM", signed())
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        if script.contains("--resume-layer") {
            assert!(String::from_utf8_lossy(&result.stdout).contains("hello, layer"));
        }
    }
}

#[test]
fn snapshot_and_clone_usage_errors_return_exit_2_and_json_code() {
    for args in [
        vec!["snapshot", "--json", "--image", "x.img", "--", "prog"],
        vec!["snapshot", "--json", "--out", "s.snap", "--", "prog"],
        vec![
            "snapshot",
            "--json",
            "--image",
            "x.img",
            "--out",
            "s.snap",
            "--resume-layer",
            "l",
            "--",
            "prog",
        ],
        vec![
            "run",
            "--json",
            "--image",
            "x.img",
            "--checked",
            "1:2:3:4:5:6:7",
            "--",
            "prog",
        ],
        vec![
            "run",
            "--json",
            "--clone",
            "s.snap",
            "--checked",
            "bad-token",
            "--image",
            "x.img",
        ],
        vec![
            "run", "--json", "--clone", "s.snap", "--image", "x.img", "--", "prog",
        ],
        vec![
            "run",
            "--json",
            "--clone",
            "s.snap",
            "--image",
            "x.img",
            "--resume-layer",
            "l",
        ],
        vec![
            "run",
            "--json",
            "--clone",
            "s.snap",
            "--image",
            "x.img",
            "--deterministic",
            "7",
        ],
        vec![
            "run",
            "--json",
            "--image",
            "x.img",
            "--deterministic",
            "not-a-number",
            "--",
            "prog",
        ],
        vec![
            "run",
            "--json",
            "--image",
            "x.img",
            "--input",
            "a",
            "--input-file",
            "b",
            "--",
            "prog",
        ],
    ] {
        let out = poet_vm(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert_eq!(stderr_json(&out)["code"], "usage", "{args:?}");
    }
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn snapshot_clone_input_and_checked_round_trip_match_schema() {
    let dir = scratch("snapshot-clone");
    let image = image_with_readme();
    let pause = program(poet_vm_testkit::PAUSE, "pause.elf");
    let exit_prog = program(poet_vm_testkit::EXIT_STATUS, "exit.elf");
    let snap_path = dir.join("warm.snapshot");
    let input_path = dir.join("payload.bin");
    std::fs::write(&input_path, b"w 1 r").unwrap();

    // Create a snapshot at the pause program's stdin wait.
    let out = poet_vm(&[
        "snapshot",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--out",
        snap_path.to_str().unwrap(),
        "--",
        pause.to_str().unwrap(),
        "4",
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let snap_json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("snapshot json");
    check_against("snapshot", &snap_json);
    assert_eq!(snap_json["output"], "ready 4\n");
    assert_eq!(snap_json["output_len"], 8);
    assert!(snap_json["memory_bytes"].as_u64().unwrap() >= 4 << 20);
    let checked = snap_json["checked"].as_str().unwrap().to_string();

    // Clone 1: inline --input with verified --checked token writes 2 MiB and reads checksum.
    let clone1 = poet_vm(&[
        "run",
        "--json",
        "--clone",
        snap_path.to_str().unwrap(),
        "--checked",
        &checked,
        "--image",
        image.to_str().unwrap(),
        "--input",
        "w 2 r",
    ]);
    assert_eq!(
        clone1.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&clone1.stderr)
    );
    let v1 = stdout_json(&clone1);
    assert_eq!(v1["status"], 0);
    assert!(v1["output"].as_str().unwrap().contains("read 5\n"));

    // Clone 2: --input-file writes 1 MiB from the clean snapshot (different checksum from clone 1).
    let clone2 = poet_vm(&[
        "run",
        "--json",
        "--clone",
        snap_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--input-file",
        input_path.to_str().unwrap(),
    ]);
    assert_eq!(
        clone2.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&clone2.stderr)
    );
    let v2 = stdout_json(&clone2);
    assert_eq!(v2["status"], 0);
    assert_ne!(
        v1["output"], v2["output"],
        "isolated clones must not observe each other's writes"
    );

    // Clone 3: read-only clone matches fresh run after pause.
    let clone3 = poet_vm(&[
        "run",
        "--json",
        "--clone",
        snap_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--input",
        "r",
    ]);
    assert_eq!(clone3.status.code(), Some(0));
    let v3 = stdout_json(&clone3);
    assert_ne!(v3["output"], v1["output"]);
    assert_ne!(v3["output"], v2["output"]);

    // Error paths: program exits before reading stdin -> not_paused (exit 2).
    let unpaused_snap = dir.join("unpaused.snapshot");
    let unpaused = poet_vm(&[
        "snapshot",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--out",
        unpaused_snap.to_str().unwrap(),
        "--",
        exit_prog.to_str().unwrap(),
    ]);
    assert_eq!(unpaused.status.code(), Some(2));
    assert_eq!(stderr_json(&unpaused)["code"], "not_paused");

    // Passing --deterministic or --resume-layer with --clone -> usage error (exit 2).
    let refused = poet_vm(&[
        "run",
        "--json",
        "--clone",
        snap_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--deterministic",
        "7",
    ]);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(stderr_json(&refused)["code"], "usage");

    let refused_resume = poet_vm(&[
        "run",
        "--json",
        "--clone",
        snap_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
        "--resume-layer",
        dir.join("prior.layer").to_str().unwrap(),
    ]);
    assert_eq!(refused_resume.status.code(), Some(2));
    assert_eq!(stderr_json(&refused_resume)["code"], "usage");

    // Missing snapshot -> snapshot_unreadable (exit 2).
    let missing = poet_vm(&[
        "run",
        "--json",
        "--clone",
        dir.join("missing.snapshot").to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
    ]);
    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(stderr_json(&missing)["code"], "snapshot_unreadable");

    // Damaged snapshot -> snapshot_damaged (exit 2).
    let damaged_path = dir.join("damaged.snapshot");
    std::fs::write(&damaged_path, b"not-a-snapshot").unwrap();
    let damaged = poet_vm(&[
        "run",
        "--json",
        "--clone",
        damaged_path.to_str().unwrap(),
        "--image",
        image.to_str().unwrap(),
    ]);
    assert_eq!(damaged.status.code(), Some(2));
    assert_eq!(stderr_json(&damaged)["code"], "snapshot_damaged");
}

#[test]
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn deterministic_flag_repeats_identically_and_varies_with_seed() {
    let dir = scratch("deterministic-cli");
    let image = image_with_readme();
    let det = program(poet_vm_testkit::DETERMINISM, "det.elf");
    let pause = program(poet_vm_testkit::PAUSE, "pause.elf");

    let run_det = |seed: &str| {
        let out = poet_vm(&[
            "run",
            "--json",
            "--image",
            image.to_str().unwrap(),
            "--deterministic",
            seed,
            "--",
            det.to_str().unwrap(),
        ]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        stdout_json(&out)["output"].as_str().unwrap().to_string()
    };

    let first = run_det("7");
    let second = run_det("7");
    let other = run_det("8");
    assert_eq!(first, second, "same seed must produce identical output");
    assert_ne!(first, other, "different seed must vary random output");

    // Deterministic snapshot + two clones produce identical deterministic output.
    let snap = dir.join("det.snapshot");
    let created = poet_vm(&[
        "snapshot",
        "--json",
        "--image",
        image.to_str().unwrap(),
        "--out",
        snap.to_str().unwrap(),
        "--deterministic",
        "99",
        "--",
        pause.to_str().unwrap(),
        "2",
    ]);
    assert_eq!(created.status.code(), Some(0));
    let snap_json: serde_json::Value = serde_json::from_slice(&created.stdout).unwrap();
    check_against("snapshot", &snap_json);

    let clone_run = || {
        let out = poet_vm(&[
            "run",
            "--json",
            "--clone",
            snap.to_str().unwrap(),
            "--image",
            image.to_str().unwrap(),
            "--input",
            "w 1 r",
        ]);
        assert_eq!(out.status.code(), Some(0));
        stdout_json(&out)["output"].as_str().unwrap().to_string()
    };
    assert_eq!(clone_run(), clone_run());
}
