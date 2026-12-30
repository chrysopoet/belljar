//! Locks between the processes of a world on the hypervisor: a child waits for its
//! parent's `flock` and record locks and takes them once they are let go, a cycle of record locks
//! is `EDEADLK`, and a lock goes with the process that held it. Runs on macOS on Apple silicon.
//! One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::World;
use belljar_hvf::HvfPlatform;
use belljar_testkit::LOCKS;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-locks-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Runs `locks CASE /README.md` over an image of `README.md`, with a layer, so a write lock is
/// allowed.
fn run(case: &str) -> (i32, String) {
    let dir = scratch(case);
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello, locks\n");
    let image = dir.join("tree.img");
    std::fs::write(&image, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    let argv = vec![
        b"/bin/locks".to_vec(),
        case.as_bytes().to_vec(),
        b"/README.md".to_vec(),
    ];
    let world = World::new(LOCKS.to_vec())
        .image(&image)
        .layer(dir.join("run.layer"))
        .args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let (result, report) = platform.observe_run(&world, 8, std::time::Duration::MAX);
    let out = result.expect("the world runs");
    if case == "flock" {
        assert!(
            report
                .intervals
                .iter()
                .any(|i| i.cause == belljar_hvf::waits::Cause::Lock)
        );
    }
    assert_eq!(report.operation, 8);
    assert_eq!(report.covered + report.other, report.elapsed);
    drop(platform);
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_child_waits_for_its_parents_flock_and_takes_it_once_let_go() {
    let _turn = turn();
    assert_eq!(run("flock"), (0, "flock ok\n".to_string()));
}

#[test]
fn a_child_waits_for_its_parents_record_lock_and_f_getlk_names_the_parent() {
    let _turn = turn();
    assert_eq!(run("record"), (0, "record ok\n".to_string()));
}

#[test]
fn a_cycle_of_record_locks_is_edeadlk() {
    let _turn = turn();
    assert_eq!(run("deadlock"), (0, "deadlock ok\n".to_string()));
}

#[test]
fn a_record_lock_goes_with_the_process_that_held_it() {
    let _turn = turn();
    assert_eq!(run("exit"), (0, "exit ok\n".to_string()));
}
