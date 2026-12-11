//! A program linked low, at 0x400000 as a program built without `-pie` is, below the sentry's
//! block (ADR 0045): it starts, grows its break, runs threads and forks, and `execve` moves
//! between it and a program above the block, in both directions. Runs on macOS on Apple silicon.
//! One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod modes;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::{ARGS, EXEC, EXIT_STATUS, low};
use carboy_testkit::{FakeTree, MemSink};
use modes::WithModes;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// An image with the programs above the block in `bin` and the low ones as `bin/<name>_low`.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-low-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("low.img");
    let mut tree = FakeTree::new();
    let names = [
        "bin/exec",
        "bin/args",
        "bin/exec_low",
        "bin/args_low",
        "bin/fork_low",
    ];
    tree.file(b"bin/exec", EXEC);
    tree.file(b"bin/args", ARGS);
    tree.file(b"bin/exec_low", low("exec"));
    tree.file(b"bin/args_low", low("args"));
    tree.file(b"bin/fork_low", low("fork"));
    let source = WithModes::new(tree, &names);
    let sink = MemSink::new();
    carboy::build::snapshot_with(&source, &sink, 1).expect("a snapshot");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    path
}

fn run(program: &[u8], argv: &[&str]) -> (i32, String) {
    let world = World::new(program.to_vec())
        .image(image())
        .args(argv.iter().map(|a| a.as_bytes().to_vec()).collect());
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_program_linked_at_0x400000_runs_and_ends_with_its_status() {
    let _turn = turn();
    assert_eq!(
        run(low("exit_status"), &["exit_status"]),
        (42, "exiting\n".to_string())
    );
    // The same code above the block, for the same answer.
    assert_eq!(
        run(EXIT_STATUS, &["exit_status"]),
        (42, "exiting\n".to_string())
    );
}

#[test]
fn a_low_program_has_a_break_and_mappings() {
    let _turn = turn();
    let (status, text) = run(low("heap"), &["heap"]);
    assert_eq!(status, 0, "a check failed:\n{text}");
    assert!(text.contains("failed: 0"), "{text}");
}

#[test]
fn a_low_program_runs_threads_whose_sentry_stacks_are_in_the_sentry_area() {
    let _turn = turn();
    let (status, text) = run(low("threads"), &["threads", "sum", "8", "20000"]);
    assert_eq!(status, 0, "{text}");
}

#[test]
fn a_low_program_forks_and_each_side_sees_only_its_own_writes() {
    let _turn = turn();
    for case in [&["private"][..], &["many", "8"], &["tables"], &["exec"]] {
        let mut argv = vec!["/bin/fork_low"];
        argv.extend(case);
        let (status, text) = run(low("fork"), &argv);
        assert_eq!(status, 0, "{case:?}: {text}");
    }
}

#[test]
fn execve_goes_from_a_low_program_to_one_above_and_back() {
    let _turn = turn();
    let args = "registers: clear\narg: args\narg: a b\nenv: FROM=exec\n";
    assert_eq!(
        run(low("exec"), &["/bin/exec_low", "/bin/args", "args", "a b"]),
        (0, args.to_string()),
        "low to above"
    );
    assert_eq!(
        run(EXEC, &["/bin/exec", "/bin/args_low", "args", "a b"]),
        (0, args.to_string()),
        "above to low"
    );
    assert_eq!(
        run(
            low("exec"),
            &["/bin/exec_low", "/bin/args_low", "args", "a b"]
        ),
        (0, args.to_string()),
        "low to low"
    );
}
