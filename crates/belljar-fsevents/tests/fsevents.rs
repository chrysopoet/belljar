//! FSEvents on the machine: the journal contract over a real folder, the reading of flags, and a
//! hinted refresh that equals a walk.

use belljar_fsevents::{Event, FsEvents, flags, hint_of};
use belljar_image::journal::{Dirty, Hint, Journal, Token, WalkReason};

fn ev(path: &str, flags: u32) -> Event {
    Event {
        path: path.as_bytes().to_vec(),
        flags,
    }
}

#[test]
fn flags_are_read_in_one_place() {
    let root = b"/r/tree";
    assert_eq!(
        hint_of(
            root,
            &[
                ev("/r/tree/a/", 0),
                ev("/r/other", 0),
                ev("/r/tree", 0),
                ev("", flags::HISTORY_DONE)
            ]
        ),
        Hint::Folders(vec![
            Dirty {
                path: b"".to_vec(),
                subtree: false
            },
            Dirty {
                path: b"a".to_vec(),
                subtree: false
            },
        ])
    );
    assert_eq!(
        hint_of(root, &[ev("/r/tree/a", flags::MUST_SCAN_SUB_DIRS)]),
        Hint::Folders(vec![Dirty {
            path: b"a".to_vec(),
            subtree: true
        }])
    );
    assert_eq!(
        hint_of(root, &[ev("/r/tree/a", flags::KERNEL_DROPPED)]),
        Hint::Everything(WalkReason::Dropped)
    );
    assert_eq!(
        hint_of(root, &[ev("/r/tree/a", flags::USER_DROPPED)]),
        Hint::Everything(WalkReason::Dropped)
    );
    assert_eq!(
        hint_of(root, &[ev("/", flags::EVENT_IDS_WRAPPED)]),
        Hint::Everything(WalkReason::Rewound)
    );
    assert_eq!(
        hint_of(root, &[ev("/r", flags::ROOT_CHANGED)]),
        Hint::Everything(WalkReason::RootChanged)
    );
    assert_eq!(
        hint_of(root, &[ev("/r/tree/m", flags::MOUNT)]),
        Hint::Everything(WalkReason::RootChanged)
    );
    assert_eq!(
        hint_of(root, &[ev("/elsewhere", flags::MOUNT)]),
        Hint::Folders(vec![])
    );
    // A sibling whose name starts with the root's is not under it.
    assert_eq!(hint_of(root, &[ev("/r/tree2/x", 0)]), Hint::Folders(vec![]));
}

#[test]
fn a_token_from_elsewhere_walks() {
    let dir = std::env::temp_dir().join(format!("carboy-fse-tok-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let j = FsEvents::new(&dir).unwrap();
    assert_eq!(
        j.changes(&Token(vec![1, 2, 3]), u64::MAX),
        Hint::Everything(WalkReason::Rewound)
    );
    if cfg!(target_os = "macos") {
        let mut t = j.now().unwrap();
        t.0[0] ^= 0xff;
        assert_eq!(
            j.changes(&t, u64::MAX),
            Hint::Everything(WalkReason::Rewound),
            "another volume's journal"
        );
    } else {
        assert!(j.now().is_err(), "FSEvents is macOS only");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn a_real_folder_passes_the_journal_contract() {
    let dir = std::env::temp_dir().join(format!("carboy-fse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for i in 0..7 {
        std::fs::create_dir_all(dir.join(format!("d{i}/sub"))).unwrap();
    }
    let j = FsEvents::new(&dir).unwrap();
    belljar_testkit::image::check_journal(&j, &mut |i| {
        match i % 3 {
            0 => std::fs::write(dir.join(format!("d{i}/sub/new")), b"x").unwrap(),
            1 => std::fs::create_dir(dir.join(format!("d{i}/sub/made"))).unwrap(),
            _ => std::fs::remove_dir(dir.join(format!("d{i}/sub"))).unwrap(),
        }
        if i % 3 == 2 {
            format!("d{i}").into_bytes()
        } else {
            format!("d{i}/sub").into_bytes()
        }
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A line kept current from FSEvents reads only what changed, and gives the image a walk gives.
#[cfg(target_os = "macos")]
#[test]
fn a_line_refreshed_from_fsevents_equals_a_walk() {
    use belljar_image::build::Refresh;
    let dir = std::env::temp_dir().join(format!("carboy-fse-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tree = dir.join("tree");
    for d in 0..30 {
        std::fs::create_dir_all(tree.join(format!("d{d}"))).unwrap();
        std::fs::write(tree.join(format!("d{d}/f")), b"x").unwrap();
    }
    let source = belljar_layer::walk::DirSource::new(&tree);
    let journal = FsEvents::new(&tree).unwrap();
    let line = belljar_layer::Line::new(dir.join("line"));
    line.refresh_from(&source, &journal).unwrap();
    std::fs::write(tree.join("d4/new"), b"new").unwrap();
    std::fs::remove_file(tree.join("d9/f")).unwrap();
    // Wait for the journal to record both, as a caller that refreshes at each turn would see.
    let token_before = line.current_path().unwrap();
    let start = std::time::Instant::now();
    let done = loop {
        let r = line.refresh_from(&source, &journal).unwrap();
        let m = line.current().unwrap().unwrap();
        let seen = m.image().find(b"d4/new").unwrap().is_some()
            && m.image().find(b"d9/f").unwrap().is_none();
        if seen || start.elapsed() > belljar_testkit::image::JOURNAL_SETTLE {
            break r;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    assert_ne!(line.current_path().unwrap(), token_before);
    assert_eq!(done.walked, None, "the journal's hint was used");
    let walked = belljar_layer::snapshot(&source, &dir.join("walk.img")).unwrap();
    let m = line.current().unwrap().unwrap();
    assert_eq!(m.image().digest(), walked.digest);
    assert!(matches!(
        done.refresh,
        Refresh::Made(_) | Refresh::Unchanged
    ));
    drop(m);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// ADR k7qa: a token behind by more events than a walk of the image costs is walked
/// with `Behind`; a token ahead of the journal is another journal's.
#[test]
fn a_token_far_behind_is_walked() {
    use belljar_fsevents::behind;
    assert_eq!(
        behind(10, 5, 100),
        Some(Hint::Everything(WalkReason::Rewound))
    );
    assert_eq!(behind(5, 5, 0), None, "nothing behind replays");
    assert_eq!(behind(0, 1_000, 100_000), None);
    assert_eq!(
        behind(0, 300_000_000, 100_000),
        Some(Hint::Everything(WalkReason::Behind))
    );
    if cfg!(target_os = "macos") {
        let dir = std::env::temp_dir().join(format!("carboy-fse-behind-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let j = FsEvents::new(&dir).unwrap();
        let mut t = j.now().unwrap();
        // A token from event 0 is billions of events behind on any Mac in use.
        t.0[16..].copy_from_slice(&0u64.to_le_bytes());
        assert_eq!(j.changes(&t, 10), Hint::Everything(WalkReason::Behind));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
