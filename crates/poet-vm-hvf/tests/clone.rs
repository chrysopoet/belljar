//! Clones of a running world (ADR pn7j): a world kept where its program waits for its standard
//! input, and clones that go on from there, each with its own input and its own writes. Runs on
//! macOS on Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Checked, Error, Platform, World};
use poet_vm_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-clone-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn image(dir: &std::path::Path, text: &[u8]) -> PathBuf {
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", text);
    let path = dir.join(format!("tree-{}.img", text.len()));
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn pause(image: &std::path::Path, args: &[&str]) -> World {
    World::new(poet_vm_testkit::PAUSE.to_vec())
        .image(image)
        .args(args.iter().map(|a| a.as_bytes().to_vec()).collect())
}

fn text(out: &[u8]) -> String {
    String::from_utf8_lossy(out).into_owned()
}

/// The checksum `pause` prints for `mib` MiB of which the first `written` MiB were written: the
/// same sum the program makes.
fn sum(mib: u64, written: u64) -> u64 {
    let mut s = 0u64;
    for i in (0..mib << 20).step_by(4096) {
        let value = if i < written << 20 { 2 } else { 1 };
        s = s.wrapping_mul(31).wrapping_add(value + i);
    }
    s
}

#[test]
fn prepared_clones_discard_private_writes_and_switch_snapshots_and_worlds() {
    let _turn = turn();
    let dir = scratch("prepared");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().unwrap().with_prepared_clones();
    let path = dir.join("warm");
    let other = dir.join("other");
    for (file, size) in [(&path, "2"), (&other, "1")] {
        platform
            .snapshot(&pause(&img, &["pause", size]), file)
            .unwrap();
    }
    let clone = |input: &[u8]| World::clone_of(&path).image(&img).input(input.to_vec());
    for (input, written) in [("w 2 r", 2), ("r", 0), ("w 1 r", 1), ("r", 0)] {
        let out = platform.run(&clone(input.as_bytes())).unwrap();
        assert_eq!(
            text(&out.output),
            format!("sum={}\nread {}\n", sum(2, written), input.len())
        );
    }
    // Replace the name while the old inode may still be mapped.
    std::fs::rename(&other, &path).unwrap();
    let out = platform.run(&clone(b"r")).unwrap();
    assert_eq!(text(&out.output), format!("sum={}\nread 1\n", sum(1, 0)));
    let fresh = pause(&img, &["pause", "2"]).input(b"r".to_vec());
    let out = platform.run(&fresh).unwrap();
    assert_eq!(
        text(&out.output),
        format!("ready 2\nsum={}\nread 1\n", sum(2, 0))
    );
    std::fs::write(&other, b"damaged").unwrap();
    platform.run(&clone(b"r")).unwrap();
    std::fs::rename(&other, &path).unwrap();
    assert!(matches!(
        platform.run(&clone(b"r")),
        Err(Error::SnapshotDamaged { .. })
    ));
    assert_eq!(platform.run(&fresh).unwrap().status, 0);
    drop(platform);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn clones_go_on_from_the_snapshot_and_none_sees_another_clones_writes() {
    let _turn = turn();
    let dir = scratch("two");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("warm.snapshot");
    let snap = platform
        .snapshot(&pause(&img, &["pause", "8"]), &path)
        .expect("the world is kept");
    assert_eq!(
        text(&snap.output),
        "ready 8\n",
        "the output before the wait"
    );
    assert!(snap.memory >= 8 << 20, "{} bytes kept", snap.memory);
    assert_eq!(snap.path, path);

    let writer = platform
        .run(&World::clone_of(&path).image(&img).input(b"w 8 r".to_vec()))
        .expect("the first clone");
    assert_eq!(
        (writer.status, text(&writer.output)),
        (0, format!("sum={}\nread 5\n", sum(8, 8))),
        "a clone writes its memory and reads its own writes back"
    );
    let reader = platform
        .run(&World::clone_of(&path).image(&img).input(b"w 2 r".to_vec()))
        .expect("the second clone");
    assert_eq!(
        text(&reader.output),
        format!("sum={}\nread 5\n", sum(8, 2)),
        "a clone starts from the snapshot, not from the last clone's pages"
    );
    // The same program run whole, from its start, with the same input.
    let whole = platform
        .run(&pause(&img, &["pause", "8"]).input(b"w 2 r".to_vec()))
        .expect("a world from its start");
    assert_eq!(
        text(&whole.output),
        format!("ready 8\n{}", text(&reader.output)),
        "a clone gives what the whole run gives after the wait"
    );
    let checked = poet_vm_layer::ExtentFile::open(&path).expect("the snapshot is unchanged");
    assert_eq!(checked.digest(), snap.digest);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn composed_reads_survive_a_cancelled_sibling() {
    let _turn = turn();
    let dir = scratch("composed");
    let img = image(&dir, b"granted bytes\n");
    let base = std::fs::read(&img).unwrap();
    let path = dir.join("shared.snapshot");
    let mut host = HvfPlatform::new().unwrap();
    let separate = || pause(&img, &["pause", "2"]);
    let snapshot = host.snapshot(&separate(), &path).unwrap();
    let cloned = || World::clone_of(&path).image(&img);

    for (world, prefix) in [(separate(), "ready 2\n"), (cloned(), "")] {
        let run = host.run(&world.input(b"w 2 r f".to_vec())).unwrap();
        assert_eq!(run.status, 0);
        assert_eq!(
            text(&run.output),
            format!("{prefix}sum={}\ngranted bytes\nread 7\n", sum(2, 2))
        );
    }

    for world in [separate(), cloned()] {
        let cancel = poet_vm::Cancel::new();
        let waiting = world.input(b"w 2 s 5000".to_vec()).cancelled_by(&cancel);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                cancel.cancel();
            });
            assert_eq!(host.run(&waiting), Err(Error::Cancelled));
        });
        // Reuse the same host immediately. Each reader must see the original pages.
        for (reader, prefix) in [(separate(), "ready 2\n"), (cloned(), "")] {
            let run = host.run(&reader.input(b"r f".to_vec())).unwrap();
            assert_eq!(run.status, 0);
            assert_eq!(
                text(&run.output),
                format!("{prefix}sum={}\ngranted bytes\nread 3\n", sum(2, 0))
            );
        }
    }
    drop(host);
    assert_eq!(std::fs::read(&img).unwrap(), base);
    let checked = poet_vm_layer::ExtentFile::open(&path).unwrap();
    assert_eq!(checked.digest(), snapshot.digest);
    drop(checked);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_world_that_ends_before_it_reads_is_not_kept_and_leaves_no_file() {
    let _turn = turn();
    let dir = scratch("ends");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("none.snapshot");
    let world = World::new(poet_vm_testkit::EXIT_STATUS.to_vec()).image(&img);
    assert_eq!(
        platform.snapshot(&world, &path),
        Err(Error::NotPaused { status: 42 })
    );
    assert!(!path.exists());
    let layer = dir.join("not-paused.layer");
    assert_eq!(
        platform.snapshot(&world.layer(&layer), &path),
        Err(Error::NotPaused { status: 42 })
    );
    assert!(!layer.exists() && !path.exists());
    // Given input the program reads, a world is kept only at the read with none left.
    let snap = platform
        .snapshot(&pause(&img, &["pause", "1"]).input(b"w 1 ".to_vec()), &path)
        .expect("kept at the read after its input");
    let clone = platform
        .run(&World::clone_of(&snap.path).image(&img).input(b"r".to_vec()))
        .expect("a clone");
    assert_eq!(
        text(&clone.output),
        format!("sum={}\nread 5\n", sum(1, 1)),
        "the clone has the world's input before its own"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn waiting_clone_receives_once_after_validation_and_can_abandon_a_request() {
    let _turn = turn();
    let dir = scratch("waiting");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().unwrap();
    let path = dir.join("warm.snapshot");
    let fresh = pause(&img, &["pause", "1"]);
    platform.snapshot(&fresh, &path).unwrap();
    let world = World::clone_of(&path).image(&img);
    for bad in [
        fresh,
        world.clone().input(vec![1]),
        world.clone().layer(dir.join("unused")),
        World::clone_of(&path).image(image(&dir, b"other")),
    ] {
        assert!(
            platform
                .run_waiting_clone(&bad, || panic!("invalid request"))
                .is_err()
        );
    }
    assert_eq!(
        platform.run_waiting_clone(&world, || None),
        Err(Error::Cancelled)
    );
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        platform.run_waiting_clone(&world, || panic!("receiver lost"))
    }));
    assert!(interrupted.is_err());
    let cancel = poet_vm::Cancel::new();
    cancel.cancel();
    assert_eq!(
        platform.run_waiting_clone(&world.clone().cancelled_by(&cancel), || panic!("cancelled")),
        Err(Error::Cancelled)
    );
    for input in [b"w 1 r".to_vec(), b"r".to_vec(), Vec::new()] {
        let expected = platform.run(&world.clone().input(input.clone())).unwrap();
        let actual = platform.run_waiting_clone(&world, || Some(input)).unwrap();
        assert_eq!(
            (actual.status, actual.output),
            (expected.status, expected.output)
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn waiting_clone_signals_readiness_after_mapping_and_before_guest_output() {
    thread_local! {
        static PHASES: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let _turn = turn();
    let dir = scratch("hand-off");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().unwrap().with_clone_probe(|name| {
        PHASES.with_borrow_mut(|phases| phases.push(name));
    });
    let path = dir.join("warm.snapshot");
    platform
        .snapshot(&pause(&img, &["pause", "1"]), &path)
        .unwrap();
    let world = World::clone_of(&path).image(img);
    let out = platform
        .run_waiting_clone(&world, || {
            PHASES.with_borrow_mut(|phases| phases.push("request"));
            Some(vec![b' '])
        })
        .unwrap();
    assert_eq!(out.output, b"read 1\n");
    PHASES.with_borrow(|phases| {
        assert_eq!(
            phases.as_slice(),
            [
                "ready", "mapped", "request", "restored", "enter", "exit", "output", "ended"
            ]
        );
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn warm_calls_match_fresh_calls_and_preserve_the_parent_limits() {
    let _turn = turn();
    let dir = scratch("events");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().unwrap();
    let path = dir.join("warm.snapshot");
    let fresh = pause(&img, &["pause", "1"]).memory(64 << 20);
    platform.snapshot(&fresh, &path).unwrap();
    let world = World::clone_of(&path).image(img);
    assert!(matches!(
        platform.run_waiting_clone(&world.clone().memory(128 << 20), || panic!(
            "accepted a new limit"
        )),
        Err(Error::SnapshotRefused { .. })
    ));
    for (request, written) in [("e w 1 r", 1), ("r", 0), ("e r", 0)] {
        let bytes = request.as_bytes();
        let cold = platform.run(&fresh.clone().input(bytes.to_vec())).unwrap();
        let warm = platform
            .run_waiting_clone(&world, || Some(bytes.to_vec()))
            .unwrap();
        let events = if request.starts_with('e') {
            "ready pending joined\n"
        } else {
            ""
        };
        let expected = format!("{events}sum={}\nread {}\n", sum(1, written), bytes.len());
        assert_eq!((cold.status, warm.status), (0, 0));
        assert_eq!(text(&cold.output), format!("ready 1\n{expected}"));
        assert_eq!(text(&warm.output), expected);
    }
    // Check the virtual clock against the same events from program start.
    let timed = platform
        .run(&fresh.deterministic(1).input(b"v".to_vec()))
        .unwrap();
    assert_eq!(timed.status, 0);
    assert_eq!(timed.output, b"ready 1\nready pending joined\nread 1\n");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn each_clone_wakes_its_own_workers_and_joins_the_sleeper() {
    let _turn = turn();
    let dir = scratch("workers");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("workers.snapshot");
    platform
        .snapshot(&pause(&img, &["pause", "1", "pool"]), &path)
        .unwrap();
    for n in [1, 3] {
        let out = platform
            .run(&World::clone_of(&path).image(&img).input(vec![b' '; n]))
            .unwrap();
        assert_eq!(out.status, 0);
        assert_eq!(
            text(&out.output),
            format!("workers={}\nread {n}\n", 2 * n + 1)
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_busy_sibling_or_a_resumed_layer_is_refused_and_nothing_is_written() {
    let _turn = turn();
    let dir = scratch("refused");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("refused.snapshot");
    assert!(matches!(
        platform.snapshot(&pause(&img, &["pause", "1", "thread"]), &path),
        Err(Error::SnapshotRefused { .. })
    ));
    assert!(matches!(
        platform.snapshot(
            &pause(&img, &["pause", "1"]).resume_layer(dir.join("l")),
            &path
        ),
        Err(Error::SnapshotRefused { .. })
    ));
    assert!(!path.exists());
    // The platform runs the next world as before.
    let out = platform
        .run(&World::new(poet_vm_testkit::EXIT_STATUS.to_vec()).image(&img))
        .expect("the next world");
    assert_eq!(out.status, 42);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn layered_clones_keep_open_files_and_independent_writes() {
    let _turn = turn();
    let dir = scratch("layers");
    let img = image(&dir, b"hello\n");
    let path = dir.join("world.snapshot");
    let source = dir.join("source");
    let mut platform = HvfPlatform::new().unwrap();
    let world = pause(&img, &["pause", "1", "layer"]).layer(&source);
    platform.snapshot(&world, &path).unwrap();
    let clone = World::clone_of(&path).image(&img);
    assert!(matches!(
        platform.run(&clone),
        Err(Error::SnapshotRefused { .. })
    ));
    let read = |file: &std::path::Path| {
        let bytes = poet_vm_layer::read_layer_file(file).unwrap();
        let mapped = poet_vm_layer::MappedImage::open(&img).unwrap();
        let image = mapped.image();
        let view = poet_vm_image::layer::LayerView::open(&bytes, &image).unwrap();
        view.verify().unwrap();
        let mut data = [0; 6];
        view.read_at(b"README.md", 0, &mut data).unwrap();
        data
    };
    assert_eq!(&read(&source), b"Aello\n");
    std::fs::remove_file(source).unwrap();
    for (name, value) in [("one", b'B'), ("two", b'C')] {
        let run = clone.clone().layer(dir.join(name)).input(vec![value, b'f']);
        let out = platform.run(&run).unwrap();
        assert_eq!(out.status, 0);
        assert_eq!(
            text(&out.output),
            format!("A{}llo\nread 2\n", char::from(value))
        );
        assert!(matches!(platform.run(&run), Err(Error::LayerExists { .. })));
    }
    assert_eq!(&read(&dir.join("one")), b"ABllo\n");
    assert_eq!(&read(&dir.join("two")), b"ACllo\n");
    // Keep a valid extent digest but replace the layer header. A failed restore
    // must release the mapping and leave the destination available for retry.
    let bad = dir.join("bad.snapshot");
    let file = poet_vm_layer::ExtentFile::open(&path).unwrap();
    let mut parts: Vec<_> = file
        .extents()
        .iter()
        .map(|e| (e.name, file.read(e).unwrap()))
        .collect();
    parts.iter_mut().find(|(name, _)| *name == 1).unwrap().1[0] ^= 1;
    let rows: Vec<_> = parts
        .iter()
        .map(|(name, b)| (*name, b.as_slice()))
        .collect();
    poet_vm_layer::ExtentFile::write(&bad, &rows).unwrap();
    let retry = dir.join("retry");
    let damaged = World::clone_of(bad).image(&img).layer(&retry);
    assert!(matches!(
        platform.run(&damaged),
        Err(Error::SnapshotDamaged { .. })
    ));
    assert!(!retry.exists());
    assert_eq!(
        platform
            .run(&clone.layer(retry).input(b"D".to_vec()))
            .unwrap()
            .status,
        0
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_damaged_snapshot_or_another_image_is_refused_before_anything_maps() {
    let _turn = turn();
    let dir = scratch("damaged");
    let img = image(&dir, b"hello\n");
    let other = image(&dir, b"another tree\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("warm.snapshot");
    platform
        .snapshot(&pause(&img, &["pause", "2"]), &path)
        .expect("kept");
    assert!(matches!(
        platform.run(&World::clone_of(&path).image(&other)),
        Err(Error::SnapshotMismatch { .. })
    ));
    assert!(matches!(
        platform.run(&World::clone_of(dir.join("missing")).image(&img)),
        Err(Error::SnapshotUnreadable { .. })
    ));
    assert!(matches!(
        platform.run(&World::clone_of(&path).image(&img).layer(dir.join("l"))),
        Err(Error::SnapshotRefused { .. })
    ));
    // A byte of the kept memory changed in place: the file's identity changes, so it is checked
    // again, and its digest refuses it.
    let file = poet_vm_layer::ExtentFile::open(&path).expect("whole");
    let run = file.extents().iter().last().expect("a run of the pool");
    drop(file);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[run.offset as usize + 100] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        platform.run(&World::clone_of(&path).image(&img).input(b"r".to_vec())),
        Err(Error::SnapshotDamaged { .. })
    ));
    std::fs::write(dir.join("not.snapshot"), b"not a snapshot").unwrap();
    assert!(matches!(
        platform.run(&World::clone_of(dir.join("not.snapshot")).image(&img)),
        Err(Error::SnapshotDamaged { .. })
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The snapshot at `from` written again at `to`, whole and with a valid digest, its state's bytes
/// changed by `change`: what another build of the platform would have written.
fn rewritten(from: &std::path::Path, to: &std::path::Path, change: impl Fn(&mut Vec<u8>)) {
    let file = poet_vm_layer::ExtentFile::open(from).expect("whole");
    let mut extents: Vec<(u64, Vec<u8>)> = file
        .extents()
        .iter()
        .map(|e| (e.name, file.read(e).expect("an extent")))
        .collect();
    let state = extents
        .iter_mut()
        .find(|(name, _)| *name == poet_vm_hvf::snapshot::STATE)
        .expect("a state");
    change(&mut state.1);
    let rows: Vec<(u64, &[u8])> = extents.iter().map(|(n, b)| (*n, b.as_slice())).collect();
    poet_vm_layer::ExtentFile::write(to, &rows).expect("written");
}

#[test]
fn a_snapshot_another_build_made_is_refused_as_outdated() {
    use poet_vm_hvf::snapshot::State;
    let _turn = turn();
    let dir = scratch("outdated");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("warm.snapshot");
    platform
        .snapshot(&pause(&img, &["pause", "2"]), &path)
        .expect("kept");
    // Rewritten unchanged, it still clones: the rewrite alone refuses nothing.
    let same = dir.join("same.snapshot");
    rewritten(&path, &same, |_| {});
    let out = platform
        .run(&World::clone_of(&same).image(&img).input(b"r".to_vec()))
        .expect("the same snapshot clones");
    assert_eq!(out.status, 0);
    // Another sentry made it.
    let sentry = dir.join("sentry.snapshot");
    rewritten(&path, &sentry, |bytes| {
        let mut state = State::decode(bytes).expect("a state");
        state.sentry_digest = [0; 32];
        *bytes = state.encode();
    });
    assert!(matches!(
        platform.run(&World::clone_of(&sentry).image(&img)),
        Err(Error::SnapshotOutdated { .. })
    ));
    // Its state is of another version.
    let version = dir.join("version.snapshot");
    rewritten(&path, &version, |bytes| bytes[7] = 1);
    assert!(matches!(
        platform.run(&World::clone_of(&version).image(&img)),
        Err(Error::SnapshotOutdated { .. })
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The identity of the file at `path` now, in the words the platform documents (ADR a9w2).
fn identity(path: &std::path::Path) -> Checked {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).unwrap();
    Checked::from_words([
        m.dev() as u64,
        m.ino(),
        m.len(),
        m.mtime() as u64,
        m.mtime_nsec() as u64,
        m.ctime() as u64,
        m.ctime_nsec() as u64,
    ])
}

#[test]
fn a_clone_told_its_snapshot_was_checked_skips_the_check_only_while_the_file_is_unchanged() {
    let _turn = turn();
    let dir = scratch("checked");
    let img = image(&dir, b"hello\n");
    let path = dir.join("warm.snapshot");
    let snap = {
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        platform
            .snapshot(&pause(&img, &["pause", "2"]), &path)
            .expect("kept")
    };
    assert_eq!(snap.checked, identity(&path), "the file as it was written");
    let text_form = snap.checked.to_string();
    assert_eq!(text_form.parse::<Checked>(), Ok(snap.checked));

    // A new platform, as in another process, told the identity: the clone runs.
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let clone = |c: Option<Checked>| {
        let world = World::clone_of(&path).image(&img).input(b"r".to_vec());
        match c {
            Some(c) => world.checked(c),
            None => world,
        }
    };
    let out = platform.run(&clone(Some(snap.checked))).expect("the clone");
    assert_eq!(
        (out.status, text(&out.output)),
        (0, format!("sum={}\nread 1\n", sum(2, 0)))
    );
    drop(platform);

    // The file changed in place: its identity changes, so the old one is not trusted, and the
    // digest refuses it.
    let file = poet_vm_layer::ExtentFile::open(&path).expect("whole");
    let run = file.extents().iter().last().expect("a run of the pool");
    drop(file);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[run.offset as usize + 100] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    assert!(matches!(
        platform.run(&clone(Some(snap.checked))),
        Err(Error::SnapshotDamaged { .. })
    ));
    // Told the changed file's own identity, a platform trusts it and reads no digest: the digest
    // guards against damage, and whoever gives the identity vouches for the file.
    assert!(platform.run(&clone(Some(identity(&path)))).is_ok());
    drop(platform);
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    assert!(matches!(
        platform.run(&clone(None)),
        Err(Error::SnapshotDamaged { .. })
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

unsafe extern "C" {
    fn mach_absolute_time() -> u64;
}

/// The guest's counter is the host's: a clone reads a time between the host's before and after its
/// run, so its clocks go on from its world's, never back, on any platform of the machine.
#[test]
fn a_clone_reads_the_host_counter_so_its_clocks_go_on_from_its_world() {
    let _turn = turn();
    let dir = scratch("clock");
    let img = image(&dir, b"hello\n");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let path = dir.join("warm.snapshot");
    platform
        .snapshot(&pause(&img, &["pause", "1"]), &path)
        .expect("kept");
    let ticks = |out: &[u8]| -> u64 {
        let text = text(out);
        text.split_whitespace()
            .find_map(|w| w.strip_prefix("ticks="))
            .unwrap_or_else(|| panic!("ticks in {text:?}"))
            .parse()
            .expect("a number")
    };
    // SAFETY: a plain read of the host's counter.
    let before = unsafe { mach_absolute_time() };
    let clone = platform
        .run(&World::clone_of(&path).image(&img).input(b"t".to_vec()))
        .expect("a clone");
    // SAFETY: as above.
    let after = unsafe { mach_absolute_time() };
    let now = ticks(&clone.output);
    assert!(
        (before..=after).contains(&now),
        "the clone reads the host's counter: {before} <= {now} <= {after}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
