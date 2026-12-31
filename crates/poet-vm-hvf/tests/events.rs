//! Event counters, epoll sets and a JIT's cache instructions on the hypervisor: a wait
//! in `epoll_pwait` that another thread ends, an edge that is reported once, and code written at
//! run time made visible with `dc cvau` and `ic ivau`. Runs on macOS on Apple silicon. One VM per
//! process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-events-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn run(args: &[&str]) -> (i32, String) {
    let mut argv = vec![b"events".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(poet_vm_testkit::EVENTS.to_vec())
        .image(image())
        .args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn an_epoll_wait_ends_when_another_thread_adds_to_a_counter_and_an_edge_is_reported_once() {
    let _turn = turn();
    assert_eq!(run(&["wait"]), (0, "wait ok\n".to_string()));
}

#[test]
fn an_epoll_wait_ends_when_another_thread_adds_a_ready_entry_or_changes_one_to_ready() {
    let _turn = turn();
    assert_eq!(run(&["added"]), (0, "added ok\n".to_string()));
}

#[test]
fn code_written_at_run_time_runs_after_the_cache_instructions_a_jit_uses() {
    let _turn = turn();
    assert_eq!(run(&["cache"]), (0, "cache ok\n".to_string()));
}

#[test]
fn round_trips_that_wait_in_epoll_complete() {
    let _turn = turn();
    let (status, text) = run(&["bench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":1000"), "{text}");
}
