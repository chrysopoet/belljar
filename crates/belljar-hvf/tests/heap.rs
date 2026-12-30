//! The sentry's memory calls on the hypervisor: the program that checks each call's
//! answer, a block given back to the host, and the zero bytes of a mapping after that. Runs on
//! macOS on Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::{HvfPlatform, WARM_RESERVE};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A small image: the programs need one, and do not read it.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-heap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

#[test]
fn every_memory_call_gives_the_answer_its_linux_program_expects() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::HEAP.to_vec()).image(image());
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "a check failed:\n{text}");
    assert!(text.contains("failed: 0"), "{text}");
}

#[test]
fn a_block_given_back_reads_as_zero_when_it_is_mapped_again() {
    let _turn = turn();
    // A reserve of nothing: every freed block is given back once it has been free for the hold.
    let mut platform = HvfPlatform::new()
        .expect("the platform")
        .with_warm_reserve(0);
    let world = World::new(belljar_testkit::HEAP_RELEASE.to_vec()).image(image());
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(
        out.status, 0,
        "a page after the give-back was not zero, or a call failed"
    );
}

#[test]
fn the_warm_reserve_of_a_world_is_64_mib() {
    assert_eq!(WARM_RESERVE, 64 << 20);
}

/// A world maps and touches 1 GiB, many times the old 64 MiB region, its pages read as
/// zero after it maps them again, and a second world on the platform finds the memory zeroed.
#[test]
fn a_world_maps_and_touches_one_gib_backed_on_first_touch() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    for _ in 0..2 {
        let world = World::new(belljar_testkit::TOUCH_BIG.to_vec())
            .image(image())
            .args(vec![b"touch_big".to_vec(), b"1024".to_vec()]);
        let out = platform.run(&world).expect("the world runs");
        let text = String::from_utf8_lossy(&out.output);
        assert_eq!(out.status, 0, "check {} failed: {text}", out.status);
        assert!(text.contains("\"mib\":1024"), "{text}");
    }
}

/// A touch of an address nothing maps is the program's fault, and is never backed.
#[test]
fn a_touch_of_an_address_nothing_maps_is_the_programs_fault() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::TOUCH_BIG.to_vec())
        .image(image())
        .args(vec![b"touch_big".to_vec(), b"1".to_vec(), b"u".to_vec()]);
    match platform.run(&world) {
        Err(belljar::Error::GuestFault { far, .. }) => assert_eq!(far, 0x5_0000_0000),
        other => panic!("not a fault: {other:?}"),
    }
}

/// A world with a memory ceiling is told of it, runs within it, and ends as out of memory when it
/// touches more; a fault past it is not the program's fault, and the platform's next world has
/// the machine's memory again (ADR 2qux).
#[test]
fn a_world_past_its_memory_ceiling_ends_as_out_of_memory() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let touch = |mib: &str| {
        World::new(belljar_testkit::TOUCH_BIG.to_vec())
            .image(image())
            .args(vec![b"touch_big".to_vec(), mib.as_bytes().to_vec()])
    };
    let within = platform
        .run(&touch("16").memory(64 << 20))
        .expect("the world runs within its ceiling");
    assert_eq!(within.status, 0);
    match platform.run(&touch("128").memory(64 << 20)) {
        Err(belljar::Error::OutOfMemory { limit }) => assert_eq!(limit, 64 << 20),
        other => panic!("not out of memory: {other:?}"),
    }
    // Rounded down to whole blocks, and too small for the program itself.
    match platform.run(&touch("1").memory((1 << 20) + 5)) {
        Err(belljar::Error::OutOfMemory { limit }) => assert_eq!(limit, 0),
        other => panic!("not out of memory: {other:?}"),
    }
    let after = platform
        .run(&touch("128"))
        .expect("no ceiling is left over");
    assert_eq!(after.status, 0);
}

/// `sysinfo` reports the ceiling, and `sched_getaffinity` the processors the world may be told
/// of, in a free world and a deterministic one alike (ADRs 2qux and srkc).
#[test]
fn a_world_is_told_of_its_memory_ceiling_and_its_processors() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let one = std::num::NonZeroU32::new(1).unwrap();
    let field = |text: &str, name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}=")).map(str::to_owned))
            .unwrap_or_else(|| panic!("no {name} in {text}"))
    };
    let world = World::new(belljar_testkit::DETERMINISM.to_vec())
        .image(image())
        .memory(256 << 20)
        .cpus(one);
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(field(&text, "totalram"), (256u64 << 20).to_string());
    assert_eq!(field(&text, "cpus"), "1");
    let out = platform
        .run(&world.clone().deterministic(1))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(field(&text, "totalram"), (256u64 << 20).to_string());
    let free = World::new(belljar_testkit::DETERMINISM.to_vec()).image(image());
    let told = |platform: &mut HvfPlatform, world: &World| {
        let out = platform.run(world).expect("the world runs");
        field(&String::from_utf8_lossy(&out.output), "cpus")
    };
    let many = std::num::NonZeroU32::new(64).unwrap();
    assert_eq!(
        told(&mut platform, &free.clone().cpus(many)),
        told(&mut platform, &free),
        "a ceiling above the platform's tells the platform's"
    );
}

/// A clone goes on with its snapshot's memory and processors, so one given a ceiling is refused
/// (ADRs 2qux and srkc).
#[test]
fn a_clone_given_a_ceiling_is_refused() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let clone = World::clone_of(std::env::temp_dir().join("no-such.state")).image(image());
    for world in [
        clone.clone().memory(64 << 20),
        clone.cpus(std::num::NonZeroU32::new(1).unwrap()),
    ] {
        assert!(matches!(
            platform.run(&world),
            Err(belljar::Error::SnapshotRefused { .. })
        ));
    }
}

/// `/proc/meminfo` gives a world's memory ceiling, as `sysinfo` does (ADR 2qux).
#[test]
fn proc_meminfo_gives_the_memory_ceiling() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform
        .run(
            &World::new(belljar_testkit::CAT.to_vec())
                .image(image())
                .args(vec![b"cat".to_vec(), b"/proc/meminfo".to_vec()])
                .memory(256 << 20),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert!(text.starts_with("MemTotal:         262144 kB\n"), "{text}");
}

/// A world reports the most memory it held at once (ADR z6eg): a world that touches 64 MiB holds
/// at least that and less than 32 MiB more, one that touches 1 MiB holds less than 32 MiB, and a
/// world under a ceiling never holds more than it.
#[test]
fn a_world_reports_the_most_memory_it_held_at_once() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let touch = |mib: &str| {
        World::new(belljar_testkit::TOUCH_BIG.to_vec())
            .image(image())
            .args(vec![b"touch_big".to_vec(), mib.as_bytes().to_vec()])
    };
    let big = platform.run(&touch("64")).expect("the world runs");
    assert_eq!(big.status, 0);
    assert!(
        (64 << 20..96 << 20).contains(&big.peak_memory),
        "{}",
        big.peak_memory
    );
    let small = platform.run(&touch("1")).expect("the world runs");
    assert_eq!(small.status, 0);
    assert!(
        small.peak_memory > 0 && small.peak_memory < 32 << 20,
        "each world counts its own: {}",
        small.peak_memory
    );
    let capped = platform
        .run(&touch("16").memory(64 << 20))
        .expect("the world runs");
    assert!(capped.peak_memory <= 64 << 20, "{}", capped.peak_memory);
}
