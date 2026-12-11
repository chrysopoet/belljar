//! Processes on the hypervisor (ADR 0034): `vfork` and `execve`, as `posix_spawn` does them, a
//! space for each process, `wait4`, and a process's end with its threads stopped. Runs on macOS on
//! Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod modes;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::SPAWN;
use carboy_testkit::{FakeTree, MemSink};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The image of `bin/spawn`, with its execute bit.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-processes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("spawn.img");
    let mut tree = FakeTree::new();
    tree.file(b"bin/spawn", SPAWN);
    let source = modes::WithModes::new(tree, &["bin/spawn"]);
    let sink = MemSink::new();
    carboy::build::snapshot_with(&source, &sink, 1).expect("a snapshot");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    path
}

fn run(args: &[&str]) -> (i32, String) {
    let mut argv = vec![b"/bin/spawn".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(SPAWN.to_vec()).image(image()).args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_child_is_started_and_reaped_with_its_status() {
    let _turn = turn();
    assert_eq!(
        run(&["status", "42"]),
        (0, "child 42: pid 2 ppid 1\nreaped 42\n".to_string())
    );
}

#[test]
fn the_child_shares_its_parents_memory_until_execve_and_then_has_its_own() {
    let _turn = turn();
    assert_eq!(run(&["shared"]), (0, "shared ok\n".to_string()));
}

#[test]
fn children_run_at_once_and_are_reaped_in_any_order() {
    let _turn = turn();
    assert_eq!(
        run(&["concurrent", "8"]),
        (0, "concurrent ok 8\n".to_string())
    );
}

#[test]
fn a_world_holds_64_processes_and_refuses_the_next() {
    let _turn = turn();
    // 63 children of the first process, each in a space of its own after its `execve`, then a
    // 64th refused with `EAGAIN` (ADR 0064).
    assert_eq!(
        run(&["concurrent", "63"]),
        (0, "concurrent ok 63\n".to_string())
    );
}

#[test]
fn a_child_that_ends_stops_its_threads_in_the_program_and_in_a_wait() {
    let _turn = turn();
    assert_eq!(run(&["threads"]), (0, "threads ok\n".to_string()));
}

#[test]
fn processes_waiting_on_the_same_address_do_not_wake_each_other() {
    let _turn = turn();
    assert_eq!(run(&["futex"]), (0, "futex ok\n".to_string()));
}

#[test]
fn many_children_in_turn_leave_no_space_behind() {
    let _turn = turn();
    // 200 spawns: more than the 64 processes and the tables a world has, so each child's space
    // and tables must go back when it is reaped.
    let (status, text) = run(&["bench", "200"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":200"), "{text}");
}
