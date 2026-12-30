//! A world's profile on the hypervisor: the sampler sees the program and the sentry,
//! and the sentry's program counters lie in the functions of its link map. Runs on macOS on Apple
//! silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// `bench_calls`: 100 million steps in the program, then opens, closes, reads and seeks.
fn world() -> World {
    let dir = std::env::temp_dir().join(format!("belljar-samples-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"d0000/f000.txt", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    World::new(belljar_testkit::BENCH_CALLS.to_vec())
        .image(path)
        .args(vec![b"bench_calls".to_vec()])
}

/// The sentry's code, and the functions of its link map with a size: start and size each.
fn map() -> (std::ops::Range<u64>, Vec<(u64, u64)>) {
    let mut text = 0..0;
    let mut functions = Vec::new();
    for line in belljar_hvf::SENTRY_MAP.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(start), Some(size)) = (
            f.first().and_then(|v| u64::from_str_radix(v, 16).ok()),
            f.get(2).and_then(|v| u64::from_str_radix(v, 16).ok()),
        ) else {
            continue;
        };
        match f.get(4) {
            Some(&".text") => text = start..start + size,
            Some(name) if size > 0 && !name.starts_with('.') && !name.contains(":(") => {
                functions.push((start, size))
            }
            _ => {}
        }
    }
    (text, functions)
}

#[test]
fn the_sampler_sees_the_program_and_the_sentry_in_its_functions() {
    let _t = turn();
    let mut platform = HvfPlatform::new()
        .expect("platform")
        .with_samples(Duration::from_micros(100));
    let outcome = platform.run(&world()).expect("run");
    assert_eq!(outcome.status, 0);
    let profile = platform.last_profile().expect("a profile").clone();
    assert_eq!(profile.every_ns, 100_000);
    let seen: u64 = profile.samples.iter().map(|s| s.count).sum();
    assert!(seen > 100, "seen {seen} times in {} rounds", profile.rounds);
    assert!(seen <= profile.rounds, "at most one vCPU a round here");
    let program: u64 = profile
        .samples
        .iter()
        .filter(|s| s.el == 0)
        .map(|s| s.count)
        .sum();
    let sentry: Vec<_> = profile.samples.iter().filter(|s| s.el == 1).collect();
    assert!(
        program > 0 && !sentry.is_empty(),
        "program {program}, sentry {}",
        sentry.len()
    );
    let (text, functions) = map();
    assert!(
        functions.len() > 100,
        "the map lists the sentry's functions"
    );
    let all = sentry.iter().map(|s| s.count).sum::<u64>();
    assert!(
        sentry.iter().all(|s| text.contains(&s.pc)),
        "every sample of the sentry lies in its code"
    );
    let named = sentry
        .iter()
        .filter(|s| {
            functions
                .iter()
                .any(|&(at, len)| (at..at + len).contains(&s.pc))
        })
        .map(|s| s.count)
        .sum::<u64>();
    // The rest are at the vectors, whose labels have no size: a stop is often seen as the
    // program's call enters the sentry.
    assert!(
        named * 2 >= all,
        "{named} of {all} samples of the sentry in a function"
    );
}

#[test]
fn without_a_sampler_there_is_no_profile() {
    let _t = turn();
    let mut platform = HvfPlatform::new().expect("platform");
    assert_eq!(platform.run(&world()).expect("run").status, 0);
    assert!(platform.last_profile().is_none());
}
