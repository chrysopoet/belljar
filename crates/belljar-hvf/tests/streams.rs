//! The first program's start (ADR hf8d): its environment, its working folder, and standard streams
//! the caller gives, read and written while the program runs. Runs on macOS on Apple silicon. One
//! VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use belljar::{Error, Platform, Streams, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::{ARGS, STDIO};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sealed image with a folder `work`, a file in it, and a file at the root.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bj-streams-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"work/notes.txt", b"notes\n");
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

fn stdio(case: &str) -> World {
    World::new(STDIO.to_vec())
        .args(vec![b"/stdio".to_vec(), case.as_bytes().to_vec()])
        .image(image())
}

#[test]
fn the_first_program_gets_its_environment_and_its_working_folder() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(ARGS.to_vec())
        .args(vec![b"/args".to_vec()])
        .env(vec![b"A=1".to_vec(), b"PATH=/bin".to_vec()])
        .image(image());
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert!(text.contains("env: A=1\nenv: PATH=/bin\n"), "{text}");
    let out = platform
        .run(&stdio("cwd").dir("/work"))
        .expect("the world runs");
    assert_eq!((out.status, out.output.as_slice()), (0, &b"/work\n"[..]));
    let out = platform.run(&stdio("cwd")).expect("the world runs");
    assert_eq!(out.output, b"/\n", "the root by default");
}

#[test]
fn a_working_folder_that_is_not_a_folder_of_the_image_is_refused_before_the_run() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    for path in ["/missing", "/README.md", "work"] {
        assert_eq!(
            platform.run(&stdio("cwd").dir(path)),
            Err(Error::FolderNotFound {
                path: path.to_string()
            }),
            "{path}"
        );
    }
}

#[test]
fn the_standard_streams_are_the_callers_pipes_and_nothing_is_kept_in_the_output() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (mut out_r, out_w) = std::io::pipe().unwrap();
    let (mut err_r, err_w) = std::io::pipe().unwrap();
    let (in_r, mut in_w) = std::io::pipe().unwrap();
    in_w.write_all(b"hello world\n").unwrap();
    drop(in_w);
    let streams =
        Streams::new(OwnedFd::from(out_w), OwnedFd::from(err_w)).with_input(OwnedFd::from(in_r));
    let world = stdio("streams").streams(streams);
    let out = platform.run(&world).expect("the world runs");
    drop(world);
    assert_eq!((out.status, out.output.len()), (0, 0));
    let (mut text, mut err) = (String::new(), String::new());
    out_r.read_to_string(&mut text).unwrap();
    err_r.read_to_string(&mut err).unwrap();
    assert_eq!(text, "out\nfifo\nnotty\nhello world\nend\n");
    assert_eq!(err, "err\n");
}

#[test]
fn output_reaches_the_callers_stream_while_the_program_runs() {
    let _turn = turn();
    let (out_r, out_w) = std::io::pipe().unwrap();
    let (_err_r, err_w) = std::io::pipe().unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let ended = done.clone();
    let runner = std::thread::spawn(move || {
        let mut platform = HvfPlatform::new().expect("the platform");
        let world = stdio("slow").streams(Streams::new(OwnedFd::from(out_w), OwnedFd::from(err_w)));
        let out = platform.run(&world).expect("the world runs");
        ended.store(true, Ordering::SeqCst);
        out.status
    });
    let mut lines = BufReader::new(out_r);
    let mut first = String::new();
    lines.read_line(&mut first).unwrap();
    assert_eq!(first, "first\n");
    assert!(
        !done.load(Ordering::SeqCst),
        "the first line came only at the end"
    );
    assert_eq!(runner.join().unwrap(), 0);
    let mut rest = String::new();
    lines.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "second\n");
}

#[test]
fn a_folder_given_as_a_stream_is_refused_before_the_run() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let folder = std::fs::File::open(std::env::temp_dir()).unwrap();
    let (_err_r, err_w) = std::io::pipe().unwrap();
    let world = stdio("streams").streams(Streams::new(folder, OwnedFd::from(err_w)));
    assert_eq!(
        platform.run(&world),
        Err(Error::StreamUnusable { stream: 1 })
    );
}

#[test]
fn a_program_waiting_on_the_callers_input_is_cancelled() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (_out_r, out_w) = std::io::pipe().unwrap();
    let (_err_r, err_w) = std::io::pipe().unwrap();
    // The writer stays open, so the input never ends.
    let (in_r, _in_w) = std::io::pipe().unwrap();
    let cancel = belljar::Cancel::new();
    let world = stdio("streams")
        .streams(
            Streams::new(OwnedFd::from(out_w), OwnedFd::from(err_w))
                .with_input(OwnedFd::from(in_r)),
        )
        .cancelled_by(&cancel);
    let later = cancel.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        later.cancel();
    });
    assert_eq!(platform.run(&world), Err(Error::Cancelled));
}

#[test]
fn a_snapshot_or_a_clone_with_the_callers_streams_is_refused() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (_out_r, out_w) = std::io::pipe().unwrap();
    let (_err_r, err_w) = std::io::pipe().unwrap();
    let streams = Streams::new(OwnedFd::from(out_w), OwnedFd::from(err_w));
    let path = std::env::temp_dir().join(format!("bj-streams-snap-{}", std::process::id()));
    assert!(matches!(
        platform.snapshot(&stdio("streams").streams(streams.clone()), &path),
        Err(Error::SnapshotRefused { .. })
    ));
    assert!(!path.exists(), "nothing is written");
    assert!(matches!(
        platform.run(&World::clone_of(&path).image(image()).streams(streams)),
        Err(Error::SnapshotRefused { .. })
    ));
}
