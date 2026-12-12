//! Threads on the hypervisor (ADR 0030): each on a vCPU of its own, joined through the futex, and
//! the world ended by any of them. Runs on macOS on Apple silicon. One VM per process, so the
//! tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-threads-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

fn world(args: &[&str]) -> World {
    let mut argv = vec![b"threads".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    World::new(belljar_testkit::THREADS.to_vec())
        .image(image())
        .args(argv)
}

/// The number after `"name":` in the program's JSON line.
fn field(text: &str, name: &str) -> i64 {
    let key = format!("\"{name}\":");
    let at = text
        .find(&key)
        .unwrap_or_else(|| panic!("no {name} in {text}"))
        + key.len();
    let digits: String = text[at..]
        .chars()
        .take_while(|c| *c == '-' || c.is_ascii_digit())
        .collect();
    digits.parse().unwrap()
}

#[test]
fn threads_share_memory_have_their_own_ids_and_are_joined() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(&world(&["sum", "8", "20000"]))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert_eq!(
        field(&text, "sum"),
        8 * 20000,
        "every increment of every thread: {text}"
    );
    assert_eq!(
        field(&text, "distinct"),
        1,
        "each thread its own ID: {text}"
    );
}

#[test]
fn a_futex_hands_a_word_between_two_threads_and_a_thread_starts_again_in_a_freed_slot() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(&world(&["pingpong", "2000"]))
        .expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    let out = platform
        .run(&world(&["create", "200"]))
        .expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    // The next world starts with one thread again.
    let out = platform
        .run(&world(&["sum", "2", "10"]))
        .expect("the world runs");
    assert_eq!(out.status, 0);
}

#[test]
fn a_world_runs_up_to_64_threads_and_refuses_the_next() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world(&["many"])).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert_eq!(field(&text, "started"), 63, "{text}");
    assert_eq!(field(&text, "refused"), -11, "EAGAIN: {text}");
}

#[test]
fn any_thread_ends_the_world_whatever_the_others_do() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    // The first thread waits on a futex: the end wakes it.
    let out = platform.run(&world(&["group"])).expect("the world runs");
    assert_eq!(out.status, 7);
    // The first thread runs and makes no call: the end stops its vCPU.
    let t = Instant::now();
    let out = platform.run(&world(&["busy"])).expect("the world runs");
    assert_eq!(out.status, 9);
    assert!(t.elapsed() < Duration::from_secs(5));
    // The first thread ends with `exit`; the world goes on until the last one does.
    let out = platform.run(&world(&["last"])).expect("the world runs");
    assert_eq!(out.status, 4, "the last thread's status");
    assert_eq!(out.output, b"child\n");
}

#[test]
fn a_thread_that_faults_ends_the_world_with_the_fault() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let err = platform
        .run(&world(&["fault"]))
        .expect_err("the fault ends the run");
    // The program's own syndrome: a data abort from EL0, at the address it wrote.
    assert!(
        matches!(err, Error::GuestFault { syndrome, far: 0x5_0000_0000 } if syndrome >> 26 == 0x24),
        "{err:?}"
    );
    // The platform runs the next world.
    let out = platform
        .run(&world(&["sum", "1", "1"]))
        .expect("the world runs");
    assert_eq!(out.status, 0);
}

#[test]
fn a_sleep_lasts_its_time() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(&world(&["sleep", "20000000"]))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    let secs = field(&text, "slept_ticks") as f64 / field(&text, "frequency") as f64;
    assert!((0.020..1.0).contains(&secs), "{secs} s: {text}");
}

/// ADR 0050: a block the pool hands out again is zeroed before any thread can reach it. A thread
/// that writes into a block while another thread's touch is backing it keeps what it wrote.
#[test]
fn a_write_into_a_block_another_thread_is_backing_is_kept() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(&world(&["race", "2000"]))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert_eq!(field(&text, "rounds"), 2000, "{text}");
    assert_eq!(field(&text, "lost"), 0, "no write is lost: {text}");
}

/// ADR 0081: with a second thread, a block used before is zeroed after the lock is let go, and the
/// race above still loses no write. A counts build shows the zeroing outside the lock.
#[cfg(feature = "counts")]
#[test]
fn a_block_used_before_is_zeroed_outside_the_lock_and_no_write_is_lost() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(&world(&["race", "200"]))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert_eq!(field(&text, "lost"), 0, "no write is lost: {text}");
    let counts = out.counts.expect("a counts build keeps its counts");
    let outside = counts
        .counters
        .iter()
        .find(|c| c.name == "zero_outside_bytes")
        .expect("the count")
        .value;
    assert!(
        outside >= 100 * (2 << 20),
        "most blocks zeroed outside the lock: {outside}"
    );
}
