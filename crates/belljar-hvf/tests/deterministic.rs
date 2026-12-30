//! Deterministic worlds (ADR h5d2): the same world run twice gives the same output, while the
//! same program in a world that is not deterministic does not; what it fixes is what a program
//! sees; a program that reads the counter register itself is refused. Runs on macOS on Apple
//! silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-det-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = dir.join("tree.img");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn run(platform: &mut HvfPlatform, world: &World) -> String {
    let out = platform.run(world).expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    String::from_utf8(out.output).expect("text")
}

fn field<'a>(text: &'a str, key: &str) -> &'a str {
    text.lines()
        .flat_map(str::split_whitespace)
        .find_map(|w| w.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
        .unwrap_or_else(|| panic!("{key} in {text}"))
}

/// A time the program prints as `SECONDS.NANOSECONDS`, the nanoseconds not padded.
fn seconds(text: &str) -> f64 {
    let (s, ns) = text.split_once('.').expect("seconds.nanoseconds");
    s.parse::<f64>().unwrap() + ns.parse::<f64>().unwrap() / 1e9
}

#[test]
fn fixed_instruction_turns_repeat_and_release_a_sibling_without_calls() {
    let _turn = turn();
    let img = image("spin");
    let world = World::new(belljar_testkit::DETERMINISM.to_vec())
        .image(&img)
        .args(vec![b"determinism".to_vec(), b"spin".to_vec()])
        .deterministic(1);
    let count = |steps: u32| {
        let mut platform = HvfPlatform::new()
            .unwrap()
            .with_instruction_quantum(steps.try_into().unwrap());
        let mut counts = Vec::new();
        for _ in 0..3 {
            let cancel = belljar::Cancel::new();
            let later = cancel.clone();
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let guard = std::thread::spawn(move || {
                if wait
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .is_err()
                {
                    later.cancel();
                }
            });
            let out = platform.run(&world.clone().cancelled_by(&cancel));
            let _ = done.send(());
            guard.join().unwrap();
            let out = out.unwrap();
            assert_eq!(out.status, 0);
            let text = String::from_utf8(out.output).unwrap();
            counts.push(
                text.trim()
                    .strip_prefix("spin=")
                    .unwrap()
                    .parse::<u64>()
                    .unwrap(),
            );
        }
        assert!(counts[0] > 0);
        assert!(
            counts.windows(2).all(|pair| pair[0] == pair[1]),
            "{counts:?}"
        );
        counts[0]
    };
    assert!(count(512) > count(256));
}

#[test]
fn the_same_deterministic_world_gives_the_same_output_and_another_seed_other_random_bytes() {
    let _turn = turn();
    let img = image("same");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = |seed| {
        World::new(belljar_testkit::DETERMINISM.to_vec())
            .image(&img)
            .deterministic(seed)
    };
    let first = run(&mut platform, &world(7));
    for _ in 0..4 {
        assert_eq!(
            run(&mut platform, &world(7)),
            first,
            "the same seed, the same output"
        );
    }
    let other = run(&mut platform, &world(8));
    assert_ne!(field(&other, "random"), field(&first, "random"));
    assert_ne!(field(&other, "at_random"), field(&first, "at_random"));
    // The threads ran one at a time, so no add was lost, and in the order of their sleeps.
    assert_eq!(field(&first, "counter"), "12");
    let threads: Vec<&str> = first.lines().filter(|l| l.starts_with("thread")).collect();
    assert_eq!(threads.len(), 12);
    assert_eq!(threads[0], "thread 1 line 0");

    // The same program in a world that is not deterministic: its random bytes differ.
    let free = World::new(belljar_testkit::DETERMINISM.to_vec()).image(&img);
    let (a, b) = (run(&mut platform, &free), run(&mut platform, &free));
    assert_ne!(field(&a, "random"), field(&b, "random"));
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}

#[test]
fn a_deterministic_world_is_told_of_fixed_values_and_its_clocks_count_its_own_time() {
    let _turn = turn();
    let img = image("fixed");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = run(
        &mut platform,
        &World::new(belljar_testkit::DETERMINISM.to_vec())
            .image(&img)
            .deterministic(1),
    );
    assert_eq!(field(&out, "cpus"), "1");
    assert_eq!(field(&out, "totalram"), (4u64 << 30).to_string());
    // 2000-01-01, and the sleeps of the threads (4+3+2+1 ms, three times each) on the clock.
    let start = seconds(field(&out, "realtime"));
    assert!((946_684_800.0..946_684_801.0).contains(&start), "{out}");
    let end_line = out.lines().find(|l| l.starts_with("end")).unwrap();
    let end = seconds(field(end_line, "monotonic"));
    let begin = seconds(field(&out, "monotonic"));
    assert!(
        end - begin >= 0.012,
        "the sleeps passed on the run's clock: {out}"
    );
    assert!(end - begin < 1.0, "and nothing else did: {out}");
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}

#[test]
fn deterministic_clones_preserve_clock_entropy_turns_and_counter_traps() {
    let _turn = turn();
    let img = image("counter");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let counter = World::new(belljar_testkit::DETERMINISM.to_vec())
        .image(&img)
        .args(vec![b"determinism".to_vec(), b"counter".to_vec()]);
    let free = run(&mut platform, &counter);
    assert!(free.starts_with("counter="), "{free}");
    assert!(matches!(
        platform.run(&counter.clone().deterministic(1)),
        Err(Error::GuestFault { .. })
    ));
    let snapshot = img.with_extension("snapshot");
    let parent = World::new(belljar_testkit::PAUSE.to_vec())
        .image(&img)
        .args(vec![b"pause".to_vec(), b"1".to_vec(), b"seed".to_vec()])
        .deterministic(1);
    let kept = platform.snapshot(&parent, &snapshot).unwrap();
    let child = World::clone_of(&snapshot).image(&img);
    for request in [b"r".as_slice(), b"w 1 r", b"r"] {
        let fresh = run(&mut platform, &parent.clone().input(request.to_vec()));
        let resumed = run(&mut platform, &child.clone().input(request.to_vec()));
        assert!(resumed.contains("first\nsecond\n"));
        assert_eq!(
            fresh.as_bytes(),
            [kept.output.as_slice(), resumed.as_bytes()].concat()
        );
    }
    assert!(matches!(
        platform.run(&child.input(b"t".to_vec())),
        Err(Error::GuestFault { .. })
    ));
    // The platform runs the next world as before, with the counter readable again.
    assert!(run(&mut platform, &counter).starts_with("counter="));
    std::fs::remove_dir_all(img.parent().unwrap()).unwrap();
}
