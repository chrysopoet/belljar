//! Pipes and duplicates on the hypervisor (ADR 0033): a pipe in one thread, standard output
//! pointed at it and back, and bytes carried between two threads, each waiting for the other on
//! the host. Runs on macOS on Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-pipes-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

fn run(args: &[&str]) -> (i32, String) {
    let mut argv = vec![b"pipes".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(belljar_testkit::PIPES.to_vec())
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
fn a_pipe_in_one_thread_and_standard_output_pointed_at_it() {
    let _turn = turn();
    assert_eq!(run(&["self"]), (0, "got: through the pipe\n".to_string()));
}

#[test]
fn bytes_cross_a_pipe_between_two_threads_that_wait_for_each_other() {
    let _turn = turn();
    // 1 MiB through a pipe of 64 KiB: the writer waits for room and the reader for bytes, many
    // times over, and every byte arrives in order.
    assert_eq!(
        run(&["threads", "1048576"]),
        (0, "pipe ok 1048576\n".to_string())
    );
}

#[test]
fn round_trips_between_two_threads_complete() {
    let _turn = turn();
    let (status, text) = run(&["bench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":1000"), "{text}");
}

#[test]
fn a_poll_waits_for_a_write_and_for_a_close_and_gives_up_on_time() {
    let _turn = turn();
    // A ppoll on a pipe with no limit waits for a thread that writes after 20 ms, then for its
    // close; one with a limit and nothing to wait for answers 0 events after it (ADR 0040).
    assert_eq!(run(&["poll"]), (0, "poll ok\n".to_string()));
}

#[test]
fn a_select_waits_with_its_mask_and_gives_its_sets_and_time_back() {
    let _turn = turn();
    // pselect6 on a pipe with no limit waits for a thread that writes after 20 ms, then for its
    // close; with a limit and nothing to wait for it answers 0 after it, its set emptied and no
    // time left; with a byte waiting it answers at once with nearly all its time left (ADR 0073).
    assert_eq!(run(&["select"]), (0, "select ok\n".to_string()));
}

#[test]
fn round_trips_that_wait_in_select_complete() {
    let _turn = turn();
    let (status, text) = run(&["selectbench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":1000"), "{text}");
}

#[test]
fn round_trips_that_wait_in_poll_complete() {
    let _turn = turn();
    let (status, text) = run(&["pollbench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":1000"), "{text}");
}

#[test]
fn pipes_in_every_block_of_their_buffers_keep_their_bytes() {
    let _turn = turn();
    // 126 pipes, 252 descriptors: the buffers of four 2 MiB blocks, each filled (ADR 0063).
    assert_eq!(run(&["many"]), (0, "many ok 126\n".to_string()));
}

#[test]
fn round_trips_over_a_socket_pair_complete() {
    let _turn = turn();
    let (status, text) = run(&["sockbench", "1000"]);
    assert_eq!(status, 0, "{text}");
    assert!(text.contains("\"rounds\":1000"), "{text}");
}
