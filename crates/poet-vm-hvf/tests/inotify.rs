//! inotify on the hypervisor: a blocking `read` of an instance that another thread's
//! changes end, and the cost of a write with its folder watched. Runs on macOS on Apple silicon.
//! One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-inotify-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(
        dir.join("tree.img"),
        poet_vm_testkit::image::image_of(&tree, 1),
    )
    .expect("image");
    dir
}

fn run(name: &str, args: &[&str]) -> (i32, String) {
    let dir = scratch(name);
    let mut argv = vec![b"inotify".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(poet_vm_testkit::INOTIFY.to_vec())
        .image(dir.join("tree.img"))
        .layer(dir.join("run.layer"))
        .args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_blocking_read_ends_with_another_threads_changes_in_order() {
    let _turn = turn();
    assert_eq!(run("watch", &["watch"]), (0, "watch ok\n".to_string()));
}

#[test]
fn writes_with_their_folder_watched_merge_into_one_event() {
    let _turn = turn();
    let (status, text) = run("bench", &["bench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.starts_with("{\"write\":"), "{text}");
    assert!(
        text.contains(",\"write_watched\":") && text.contains(",\"rounds\":1000,"),
        "{text}"
    );
}
