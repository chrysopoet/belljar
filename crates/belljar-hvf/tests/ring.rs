//! The ring for the sentry's writes (ADR 0021): the same bytes with the ring on as off, a host
//! thread that parks between bursts, a program that cannot forge a request, and the platform
//! contract with the ring on. Runs on macOS on Apple silicon. One VM per process, so the tests of
//! this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::sync::{Mutex, MutexGuard};

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The program's output without its last line, which gives the median of the timings.
fn bytes_of(output: &[u8]) -> &[u8] {
    let marker = b"\nmedian_ticks=";
    let at = output
        .windows(marker.len())
        .rposition(|w| w == marker)
        .expect("the program's last line gives its median");
    &output[..at]
}

/// A small image for every world: a program's sealed read zone, which the sentry requires.
fn image() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-ring-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = dir.join("tree.img");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

fn write_ring(args: &[&str]) -> World {
    let mut argv = vec![b"write_ring".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    World::new(belljar_testkit::WRITE_RING.to_vec())
        .args(argv)
        .image(image())
}

#[test]
fn the_ring_carries_the_same_bytes_as_the_ordinary_call() {
    let _turn = turn();
    let mut off = HvfPlatform::new().expect("the hypervisor");
    let ordinary = off
        .run(&write_ring(&["1000", "0"]))
        .expect("the world runs");
    assert_eq!(
        off.last_ring_stats(),
        None,
        "with the ring off there is no responder"
    );
    drop(off);

    let mut on = HvfPlatform::new().expect("the hypervisor").with_ring(true);
    let ringed = on.run(&write_ring(&["1000", "0"])).expect("the world runs");
    let stats = on.last_ring_stats().expect("the responder ran");
    assert_eq!(ordinary.status, 0);
    assert_eq!(ringed.status, 0);
    assert_eq!(bytes_of(&ringed.output), bytes_of(&ordinary.output));
    assert_eq!(
        bytes_of(&ringed.output),
        b"ABCDEFGH".repeat(1000).as_slice()
    );
    assert!(stats.served > 0, "the ring carried writes: {stats:?}");
}

#[test]
fn the_host_thread_parks_when_idle_and_the_calls_still_arrive() {
    let _turn = turn();
    // A gap of 1 ms (24,000 ticks at 24 MHz) is far past the 5 us spin time: the thread parks and
    // stays parked, since a write does not start a burst. Each write is then the ordinary call,
    // which the sentry makes when it finds the thread parked (ADR 0017, the sentry's path), so every write
    // still arrives, and the thread costs almost no CPU while it waits.
    let mut platform = HvfPlatform::new().expect("the hypervisor").with_ring(true);
    let out = platform
        .run(&write_ring(&["3", "24000"]))
        .expect("the world runs");
    let stats = platform.last_ring_stats().expect("the responder ran");
    assert_eq!(bytes_of(&out.output), b"ABCDEFGH".repeat(3).as_slice());
    assert!(stats.parks >= 1, "the thread parked while idle: {stats:?}");
    assert_eq!(
        stats.served, 0,
        "no burst, so every write took the ordinary call: {stats:?}"
    );
    assert!(
        stats.cpu_ns < 5_000_000,
        "a parked thread spends little CPU: {stats:?}"
    );
}

#[test]
fn a_program_cannot_forge_a_request_on_the_ring() {
    let _turn = turn();
    for on in [false, true] {
        let mut platform = HvfPlatform::new().expect("the hypervisor").with_ring(on);
        let world = World::new(belljar_testkit::RING_FORGE.to_vec()).image(image());
        match platform.run(&world) {
            Err(Error::GuestFault { .. }) => {}
            other => panic!("a write to the ring must fault (ring on: {on}), got {other:?}"),
        }
    }
}

#[test]
fn the_platform_passes_the_contract_with_the_ring_on() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the hypervisor").with_ring(true);
    belljar_testkit::check_platform_contract(&mut platform, &image());
}
