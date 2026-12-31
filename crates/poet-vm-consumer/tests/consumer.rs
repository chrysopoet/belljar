//! A caller of poet-vm: it runs a program over a tree in a world, reads the output and the read
//! set back, asks for a run that cannot happen, ends a run at a time limit of its own, and starts a
//! swarm from clones of a running world. Only the library crates, never the command.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use poet_vm::{Cancel, Error, Platform, World};
use poet_vm_hvf::HvfPlatform;

/// One VM per process: the tests that make a platform take turns.
fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[test]
fn a_caller_runs_a_program_over_a_tree_and_reads_back_what_it_did() {
    let _turn = turn();
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"a.txt", b"0123456789");
    tree.folder(b"dir");
    tree.file(b"dir/b.txt", b"abc");
    let dir = std::env::temp_dir().join(format!("poet-vm-consumer-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("tree.img");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("image");

    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(&World::new(poet_vm_testkit::READ_TREE.to_vec()).image(&image))
        .expect("the walk runs");
    let text = String::from_utf8_lossy(&out.output).to_string();
    assert!(text.contains("files=2"), "{text}");
    assert!(text.contains("bytes=13"), "{text}");
    assert!(
        out.reads.entries >= 4,
        "the read set holds the walk's lookups"
    );

    let refused = platform
        .run(&World::new(poet_vm_testkit::EXIT_STATUS.to_vec()).image(dir.join("none.img")));
    assert!(matches!(refused, Err(Error::ImageUnreadable { .. })));
}

/// A caller ends a run at a limit of its own with a cancel, and the run gives
/// `Cancelled`.
#[test]
fn a_caller_ends_a_run_at_its_own_time_limit() {
    let _turn = turn();
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"a.txt", b"x");
    let dir = std::env::temp_dir().join(format!("poet-vm-consumer-limit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("tree.img");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("image");

    let limit = Cancel::new();
    let timer = {
        let limit = limit.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            limit.cancel();
        })
    };
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(poet_vm_testkit::FOREVER.to_vec())
        .image(&image)
        .cancelled_by(&limit);
    use poet_vm::call::{Stop, Trigger};
    let (result, report) = platform.observe_run(&world, 1, std::time::Duration::from_millis(200));
    let error = result.unwrap_err();
    assert_eq!(report.operation, 1);
    assert_eq!(report.covered + report.other, report.elapsed);
    assert_eq!(
        report.overrun,
        report
            .elapsed
            .saturating_sub(std::time::Duration::from_millis(200))
    );
    assert_eq!(error, Error::Cancelled);
    assert_eq!(Stop::error(&error, Trigger::Deadline), Stop::Timeout);
    timer.join().expect("the timer");
}

/// A caller keeps a world where its program waits for its standard input, then starts a swarm:
/// clones of that world, each given its own input, in processes or one after another.
#[test]
fn a_caller_keeps_a_running_world_and_starts_clones_of_it() {
    let _turn = turn();
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"a.txt", b"x");
    let dir = std::env::temp_dir().join(format!("poet-vm-consumer-clone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("tree.img");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("image");

    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let warm = World::new(poet_vm_testkit::PAUSE.to_vec())
        .image(&image)
        .args(vec![b"pause".to_vec(), b"4".to_vec()]);
    let (result, report) = platform.observe_snapshot(
        &warm,
        &dir.join("warm.snapshot"),
        2,
        std::time::Duration::MAX,
    );
    let snapshot = result.expect("the world is kept");
    assert!(
        report
            .intervals
            .iter()
            .any(|i| i.cause == poet_vm_hvf::waits::Cause::Input)
    );
    assert_eq!(snapshot.output, b"ready 4\n");
    use poet_vm::call::Stop;
    assert_eq!(Stop::paused(&snapshot), Stop::Input);
    for k in 1..=3u8 {
        let input = format!("w {k} t").into_bytes();
        let out = platform
            .run(&World::clone_of(&snapshot.path).image(&image).input(input))
            .expect("a clone runs");
        let text = String::from_utf8_lossy(&out.output).to_string();
        assert_eq!(out.status, 0, "{text}");
        assert!(
            text.ends_with("read 5\n"),
            "each clone reads its own input: {text}"
        );
    }
    assert!(matches!(
        platform.run(&World::clone_of(dir.join("missing")).image(&image)),
        Err(Error::SnapshotUnreadable { .. })
    ));
    drop(platform);
    // A fork in another process gets the snapshot's identity as text, and its platform starts the
    // clone without reading the whole file again.
    let told: poet_vm::Checked = snapshot.checked.to_string().parse().expect("its text form");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(
            &World::clone_of(&snapshot.path)
                .image(&image)
                .checked(told)
                .input(b"w 1 t".to_vec()),
        )
        .expect("a clone runs");
    assert_eq!(out.status, 0);

    // A clone that speculates runs on what the machine has spare, and gives the same answer (its
    // first line is the guest's clock, which differs).
    let speculative = platform
        .run(
            &World::clone_of(&snapshot.path)
                .image(&image)
                .checked(told)
                .priority(poet_vm::Priority::Background)
                .input(b"w 1 t".to_vec()),
        )
        .expect("a background clone runs");
    assert_eq!(speculative.status, 0);
    let answer = |output: &[u8]| {
        String::from_utf8_lossy(output)
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(answer(&speculative.output), answer(&out.output));
    assert!(answer(&out.output).ends_with("read 5"));
    std::fs::remove_dir_all(&dir).expect("clean up");
}
