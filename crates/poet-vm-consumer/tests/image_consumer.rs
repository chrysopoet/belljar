//! carboy as another product uses it, through its library crates alone: pack a folder, map the
//! image, find and read files, resolve a path, and keep a read set of what was read and missed.

use std::fs;
use std::sync::atomic::AtomicU64;

use poet_vm_image::{Access, DEFAULT_MISSES, Last, ReadSet, Stop, resolve};
use poet_vm_layer::{MappedImage, snapshot};

#[test]
fn a_product_packs_a_project_reads_it_and_knows_what_it_read() {
    let dir = std::env::temp_dir().join(format!("carboy-consumer-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let project = dir.join("project");
    fs::create_dir_all(project.join("src")).unwrap();
    fs::write(project.join("Cargo.toml"), "[package]\nname = \"p\"\n").unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn f() {}\n").unwrap();
    let image_file = dir.join("project.img");

    let made = snapshot(&poet_vm_layer::walk::DirSource::new(&project), &image_file).unwrap();
    assert_eq!(made.entries, 4);
    let mapped = MappedImage::open(&image_file).unwrap();
    let image = mapped.image();

    // The read set lives in the product's own memory.
    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()))
        .map(|_| AtomicU64::new(0))
        .collect();
    let room: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &room);

    let src = image.find(b"src").unwrap().unwrap();
    let lib = resolve(
        &image,
        src.number(),
        b"./lib.rs",
        Last::Follow,
        Some(&reads),
    )
    .ok()
    .unwrap();
    reads.record(Access::Read, lib.number());
    assert_eq!(image.content(&lib).unwrap(), b"pub fn f() {}\n");
    assert!(matches!(
        resolve(&image, src.number(), b"main.rs", Last::Follow, Some(&reads)),
        Err(Stop::NotFound { .. })
    ));

    assert_eq!(reads.numbers().collect::<Vec<_>>(), vec![lib.number()]);
    assert_eq!(reads.misses().count(), 1);
    assert!(!reads.is_incomplete());
    // Windows does not delete a mapped file, so the mapping goes first.
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

/// Another product keeps a folder's images current: a line, refreshed after an edit, reads the
/// edit, and an unchanged file keeps its entry number.
#[test]
fn a_product_keeps_a_folder_current_with_a_line() {
    use poet_vm_image::build::Refresh;
    let dir = std::env::temp_dir().join(format!("carboy-consumer-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(project.join("README"), "hello\n").unwrap();
    let data = project.join("data");
    fs::write(&data, vec![7; 64 * 1024]).unwrap();
    fs::File::options()
        .write(true)
        .open(data)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000))
        .unwrap();
    let source = poet_vm_layer::walk::DirSource::new(&project);
    let line = poet_vm_layer::Line::new(dir.join("line"));
    line.refresh(&source).unwrap();
    let readme_number = {
        let m = line.current().unwrap().unwrap();

        m.image().find(b"README").unwrap().unwrap().number()
    };
    std::fs::write(project.join("src/lib.rs"), "pub fn b() {}\n").unwrap();
    assert!(matches!(line.refresh(&source).unwrap(), Refresh::Made(_)));
    let (current, base) = line.current_files().unwrap().unwrap();
    let base = base.expect("the large unchanged data file stays in the base");
    assert!(matches!(
        MappedImage::open(&current),
        Err(poet_vm_layer::FsError::Image(
            poet_vm_image::Error::NeedsBase { .. }
        ))
    ));
    let restored = MappedImage::open_on(&current, &base).unwrap();
    restored.image().verify().unwrap();
    drop(restored);
    let m = line.current().unwrap().unwrap();
    let image = m.image();
    let lib = image.find(b"src/lib.rs").unwrap().unwrap();
    assert_eq!(image.content(&lib).unwrap(), b"pub fn b() {}\n");
    assert_eq!(
        image.find(b"README").unwrap().unwrap().number(),
        readme_number
    );
    drop(m);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another product refreshes from the system's journal where there is one, and gets a walk with
/// its reason where there is not: the first refresh of a line has no token.
#[test]
fn a_product_refreshes_from_the_journal_or_learns_why_it_walked() {
    use poet_vm_image::journal::WalkReason;
    let dir = std::env::temp_dir().join(format!("carboy-consumer-fse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("a"), "a\n").unwrap();
    let source = poet_vm_layer::walk::DirSource::new(&project);
    let journal = poet_vm_fsevents::FsEvents::new(&project).unwrap();
    let line = poet_vm_layer::Line::new(dir.join("line"));
    let first = line.refresh_from(&source, &journal).unwrap();
    let expected = if line.has_token().unwrap() {
        WalkReason::NoToken
    } else {
        WalkReason::Unavailable
    };
    assert_eq!(first.walked, Some(expected));
    let full = dir.join("clean.img");
    snapshot(&source, &full).unwrap();
    assert_eq!(
        line.current().unwrap().unwrap().image().digest(),
        MappedImage::open(&full).unwrap().image().digest()
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_token_and_an_unavailable_journal_are_distinct() {
    use poet_vm_image::journal::{Hint, Journal, JournalError, Token, WalkReason};
    struct Probe(bool);
    impl Journal for Probe {
        fn now(&self) -> Result<Token, JournalError> {
            if self.0 {
                Ok(Token(vec![1]))
            } else {
                Err(JournalError {
                    detail: "offline".into(),
                })
            }
        }
        fn changes(&self, _: &Token, _: u64) -> Hint {
            Hint::Folders(Vec::new())
        }
    }
    let dir = std::env::temp_dir().join(format!("carboy-walk-{}", std::process::id()));
    let tree = dir.join("project");
    fs::create_dir_all(&tree).unwrap();
    fs::write(tree.join("a"), "one").unwrap();
    let source = poet_vm_layer::walk::DirSource::new(&tree);
    let line = poet_vm_layer::Line::new(dir.join("line"));
    for (available, reason) in [
        (true, Some(WalkReason::NoToken)),
        (false, Some(WalkReason::Unavailable)),
        (true, Some(WalkReason::NoToken)),
        (true, None),
    ] {
        if !available {
            fs::write(tree.join("second"), "two").unwrap();
        }
        let report = line.refresh_from(&source, &Probe(available)).unwrap();
        assert_eq!(report.walked, reason);
        assert_eq!(line.has_token().unwrap(), available);
        let full = dir.join("clean.img");
        snapshot(&source, &full).unwrap();
        assert_eq!(
            line.current().unwrap().unwrap().image().digest(),
            MappedImage::open(&full).unwrap().image().digest()
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Another product runs a program over a packed folder with a layer, then reads what the program
/// changed, as a changeset.
#[test]
fn a_product_reads_what_a_program_wrote_as_a_changeset() {
    use poet_vm_image::layer::{Capacity, Change, LayerView};
    let dir = std::env::temp_dir().join(format!("carboy-consumer-layer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("src")).unwrap();
    std::fs::write(project.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    std::fs::write(project.join("README"), "hello\n").unwrap();
    poet_vm_layer::snapshot(
        &poet_vm_layer::walk::DirSource::new(&project),
        &dir.join("p.img"),
    )
    .unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&dir.join("p.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let mut layer = poet_vm_layer::LayerFile::create(&dir.join("layer"), &image, cap, 8).unwrap();
    layer
        .apply(|l| l.write(b"src/lib.rs", 0, b"pub fn b() {}\n", 1_000))
        .unwrap();
    layer.apply(|l| l.remove(b"README")).unwrap();
    layer.apply(|l| l.mkdir(b"target", 0o755, 2_000)).unwrap();
    layer.flush().unwrap();
    let bytes = poet_vm_layer::read_layer_file(&dir.join("layer")).unwrap();
    let view = LayerView::open(&bytes, &image).unwrap();
    view.verify().unwrap();
    let mut changes = Vec::new();
    view.changes(&mut |p, c| changes.push((p.to_vec(), c)))
        .unwrap();
    changes.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        changes,
        vec![
            (b"README".to_vec(), Change::Removed),
            (
                b"src/lib.rs".to_vec(),
                Change::File {
                    mode: 0o644,
                    size: 14,
                    modified: 1_000,
                }
            ),
            (
                b"target".to_vec(),
                Change::Folder {
                    mode: 0o755,
                    modified: 2_000,
                },
            ),
        ]
    );
    let mut buf = [0u8; 14];
    view.read_at(b"src/lib.rs", 0, &mut buf).unwrap();
    assert_eq!(&buf, b"pub fn b() {}\n");
    // The folder itself is untouched.
    assert_eq!(std::fs::read(project.join("README")).unwrap(), b"hello\n");
    drop(layer);
    drop(mapped);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another product runs one program after another over the same image, and each starts from the
/// layer the one before flushed, so nothing is packed again between them.
#[test]
fn a_product_starts_a_run_from_the_layer_an_earlier_run_flushed() {
    use poet_vm_image::layer::{Capacity, LayerView};
    let dir = std::env::temp_dir().join(format!("carboy-consumer-again-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README"), "hello\n").unwrap();
    poet_vm_layer::snapshot(
        &poet_vm_layer::walk::DirSource::new(&project),
        &dir.join("p.img"),
    )
    .unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&dir.join("p.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let path = dir.join("layer");
    let mut first = poet_vm_layer::LayerFile::create(&path, &image, cap, 8).unwrap();
    first.apply(|l| l.mkdir(b"target", 0o755, 1)).unwrap();
    let checkpoint = first.checkpoint().unwrap();
    first.apply(|l| l.mkdir(b"discarded", 0o755, 1)).unwrap();
    first.rewind(&checkpoint).unwrap();
    first.flush_unsynced().unwrap();
    drop(first);
    let mut second = poet_vm_layer::LayerFile::open(&path, &image, 8).unwrap();
    second
        .apply(|l| l.create_file(b"target/out", 0o644, 2))
        .unwrap();
    second.flush_unsynced().unwrap();
    drop(second);
    let bytes = poet_vm_layer::read_layer_file(&path).unwrap();
    let view = LayerView::open(&bytes, &image).unwrap();
    view.verify().unwrap();
    let mut paths = Vec::new();
    view.changes(&mut |p, _| paths.push(p.to_vec())).unwrap();
    assert_eq!(paths, vec![b"target".to_vec(), b"target/out".to_vec()]);
    assert_eq!(view.generation(), 2);
    drop(mapped);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A reopened layer supplies the observations even when the editor is absent.
#[test]
fn a_saved_edit_keeps_object_identity_and_two_histories_until_a_withheld_example() {
    use poet_vm_image::layer::{Capacity, LayerView};
    use poet_vm_layer::LayerFile;

    let dir = std::env::temp_dir().join(format!("carboy-replay-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let project = dir.join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("note"), b"cat").unwrap();
    fs::write(project.join("other"), b"dog").unwrap();
    let base = dir.join("base.img");
    snapshot(&poet_vm_layer::walk::DirSource::new(&project), &base).unwrap();
    let mapped = MappedImage::open(&base).unwrap();
    let image = mapped.image();
    let original = image.find(b"note").unwrap().unwrap().number();
    let cap = Capacity {
        entries: 16,
        path_bytes: 4096,
        extents: 32,
        data_pages: 16,
    };
    let saved = dir.join("saved");
    let mut editor = LayerFile::create(&saved, &image, cap, 8).unwrap();
    editor.apply(|l| l.rename(b"note", b"moved")).unwrap();
    editor.apply(|l| l.write(b"moved", 3, b"s", 1)).unwrap();
    editor.apply(|l| l.create_file(b"note", 0o644, 2)).unwrap();
    editor.apply(|l| l.write(b"note", 0, b"cat", 3)).unwrap();
    editor.flush().unwrap();
    drop(editor);
    fs::remove_dir_all(&project).unwrap();

    let bytes = poet_vm_layer::read_layer_file(&saved).unwrap();
    let observed = LayerView::open(&bytes, &image).unwrap();
    observed.verify().unwrap();
    assert_eq!(observed.stat(b"moved").unwrap().number, original);
    assert_ne!(observed.stat(b"note").unwrap().number, original);
    let mut example = [0; 8];
    let n = observed.read_at(b"moved", 0, &mut example).unwrap();
    let example = &example[..n];
    assert_eq!(example, b"cats");

    #[derive(Debug, PartialEq, Eq, Clone, Copy)]
    enum Edit {
        Append,
        Replace,
    }
    let mut replay = LayerFile::open(&saved, &image, 8).unwrap();
    let before = replay.checkpoint().unwrap();
    let mut predicts = |edit: Edit, input: &[u8], expected: &[u8]| {
        replay.rewind(&before).unwrap();
        match edit {
            Edit::Append => {
                let end = replay.apply(|l| l.stat(input)).unwrap().size;
                replay.apply(|l| l.write(input, end, b"s", 4)).unwrap();
            }
            Edit::Replace => {
                replay.apply(|l| l.truncate(input, 0, 4)).unwrap();
                replay.apply(|l| l.write(input, 0, example, 4)).unwrap();
            }
        }
        let mut actual = [0; 8];
        let n = replay.apply(|l| l.read_at(input, 0, &mut actual)).unwrap();
        &actual[..n] == expected
    };
    let mut candidates = vec![Edit::Append, Edit::Replace];
    candidates.retain(|&edit| predicts(edit, b"note", example));
    assert_eq!(candidates, [Edit::Append, Edit::Replace]);
    candidates.retain(|&edit| predicts(edit, b"other", b"dogs"));
    assert_eq!(candidates, [Edit::Append]);
    drop(replay);
    assert_eq!(poet_vm_layer::read_layer_file(&saved).unwrap(), bytes);
    drop(mapped);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn call_blame_survives_rename_and_checkpoint_compaction() {
    use poet_vm_image::layer::Capacity;
    use poet_vm_layer::{LayerFile, Recording, resume_kept};
    let dir = std::env::temp_dir().join(format!("carboy-blame-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let project = dir.join("project");
    let store = dir.join("store");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&store).unwrap();
    fs::write(project.join("input"), b"good").unwrap();
    let base = dir.join("base.img");
    snapshot(&poet_vm_layer::walk::DirSource::new(&project), &base).unwrap();
    let mapped = MappedImage::open(&base).unwrap();
    let image = mapped.image();
    let object = image.find(b"input").unwrap().unwrap().number();
    let cap = Capacity {
        entries: 16,
        path_bytes: 4096,
        extents: 32,
        data_pages: 16,
    };
    let work = dir.join("work");
    let mut writer = Recording::new(LayerFile::create(&work, &image, cap, 1).unwrap());
    let calls = ["baseline", "move", "edit", "reuse", "move again"];
    let mut history = Vec::new();
    for (i, call) in calls.iter().enumerate() {
        match *call {
            "baseline" => (),
            "move" => writer.apply(|l| l.rename(b"input", b"tmp")).unwrap(),
            "edit" => {
                writer.apply(|l| l.write(b"tmp", 0, b"oops", 2)).unwrap();
            }
            "reuse" => {
                writer.apply(|l| l.create_file(b"input", 0o644, 3)).unwrap();
                writer.apply(|l| l.write(b"input", 0, b"good", 4)).unwrap();
            }
            _ => writer.apply(|l| l.rename(b"tmp", b"output")).unwrap(),
        }
        assert_eq!(writer.checkpoint().unwrap(), i);
        history.push((writer.keep(&store).unwrap(), None));
    }
    drop(writer);
    fs::remove_file(work).unwrap();
    let read = |(id, at)| {
        let path = dir.join("rewind");
        let mut layer = resume_kept(&store, id, at, &path, &image, 1).unwrap();
        let file = ["input", "tmp", "output"]
            .into_iter()
            .find(|name| {
                layer
                    .apply(|l| l.stat(name.as_bytes()))
                    .is_ok_and(|s| s.number == object)
            })
            .unwrap();
        let mut bytes = [0; 4];
        assert_eq!(
            layer
                .apply(|l| l.read_at(file.as_bytes(), 0, &mut bytes))
                .unwrap(),
            4
        );
        drop(layer);
        fs::remove_file(path).unwrap();
        (file, bytes)
    };
    // The scripted failure is monotone. Check that premise independently of bisection.
    let expected = [
        ("input", *b"good"),
        ("tmp", *b"good"),
        ("tmp", *b"oops"),
        ("tmp", *b"oops"),
        ("output", *b"oops"),
    ];
    for compact in [false, true] {
        if compact {
            // Only the final archive is needed. It retains all five frozen indexes.
            let last = history.last().unwrap().0;
            let keep = last.map(|b| format!("{b:02x}")).join("");
            for entry in fs::read_dir(&store).unwrap() {
                let path = entry.unwrap().path();
                if path != store.join(&keep) {
                    fs::remove_file(path).unwrap();
                }
            }
            history = (0..calls.len()).map(|i| (last, Some(i))).collect();
        }
        assert_eq!(
            history.iter().copied().map(read).collect::<Vec<_>>(),
            expected
        );
        let bad = history.partition_point(|entry| read(*entry).1 == *b"good");
        assert_eq!(calls[bad], "edit");
        assert_eq!(read(history[bad - 1]), ("tmp", *b"good"));
    }
    drop(mapped);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn identical_kept_layers_share_one_file_and_resume_private_checkpoints() {
    use poet_vm_image::layer::Capacity;
    use poet_vm_layer::{LayerFile, Recording, resume_kept};
    let dir = std::env::temp_dir().join(format!("carboy-kept-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let project = dir.join("project");
    let store = dir.join("store");
    fs::create_dir(&project).unwrap();
    fs::create_dir(&store).unwrap();
    let base = dir.join("base.img");
    snapshot(&poet_vm_layer::walk::DirSource::new(&project), &base).unwrap();
    let mapped = MappedImage::open(&base).unwrap();
    let image = mapped.image();
    let save = |name| {
        let cap = Capacity {
            entries: 16,
            path_bytes: 4096,
            extents: 32,
            data_pages: 16,
        };
        let work = dir.join(name);
        let mut writer = Recording::new(LayerFile::create(&work, &image, cap, 1).unwrap());
        writer.apply(|l| l.create_file(b"a", 0o644, 1)).unwrap();
        writer.apply(|l| l.write(b"a", 0, b"one", 2)).unwrap();
        assert_eq!(writer.checkpoint().unwrap(), 0);
        writer.apply(|l| l.rename(b"a", b"b")).unwrap();
        writer.apply(|l| l.write(b"b", 0, b"two", 3)).unwrap();
        assert_eq!(writer.checkpoint().unwrap(), 1);
        writer.apply(|l| l.write(b"b", 0, b"end", 4)).unwrap();
        let id = writer.keep(&store);
        if let Ok(expected) = id {
            assert_eq!(writer.keep(&store).unwrap(), expected);
        }
        drop(writer);
        fs::remove_file(work).unwrap();
        id
    };
    let id = save("first").unwrap();
    assert_eq!(save("second").unwrap(), id);
    assert_eq!(fs::read_dir(&store).unwrap().count(), 1);
    let original = dir.join("original");
    let mut a = resume_kept(&store, id, Some(0), &original, &image, 2).unwrap();
    let mut data = [0; 3];
    assert_eq!(a.apply(|l| l.read_at(b"a", 0, &mut data)).unwrap(), 3);
    assert_eq!(&data, b"one");
    assert!(a.apply(|l| l.stat(b"b")).is_err());
    a.apply(|l| l.write(b"a", 0, b"new", 5)).unwrap();
    a.flush().unwrap();
    drop(a);
    assert!(resume_kept(&store, id, None, &original, &image, 1).is_err());
    let mut private = LayerFile::open(&original, &image, 2).unwrap();
    private.apply(|l| l.read_at(b"a", 0, &mut data)).unwrap();
    assert_eq!(&data, b"new");
    drop(private);
    for (position, name, file, value) in [
        (Some(0), "again", b"a", b"one"),
        (Some(1), "middle", b"b", b"two"),
        (None, "latest", b"b", b"end"),
    ] {
        let mut resumed = resume_kept(&store, id, position, &dir.join(name), &image, 1).unwrap();
        assert_eq!(resumed.apply(|l| l.read_at(file, 0, &mut data)).unwrap(), 3);
        assert_eq!(&data, value);
    }
    let bad = dir.join("bad");
    assert!(resume_kept(&store, id, Some(2), &bad, &image, 1).is_err());
    assert!(resume_kept(&store, id, Some(usize::MAX), &bad, &image, 1).is_err());
    fs::write(project.join("changed"), b"x").unwrap();
    let other = dir.join("other.img");
    snapshot(&poet_vm_layer::walk::DirSource::new(&project), &other).unwrap();
    let wrong = MappedImage::open(&other).unwrap();
    assert!(resume_kept(&store, id, Some(0), &bad, &wrong.image(), 1).is_err());
    assert!(!bad.exists());
    drop(wrong);
    let archive = store.join(id.map(|byte| format!("{byte:02x}")).join(""));
    assert!(archive.is_file());
    fs::write(&archive, b"damaged").unwrap();
    assert!(resume_kept(&store, id, None, &bad, &image, 1).is_err());
    assert!(!bad.exists());
    assert!(save("collision").is_err());
    assert_eq!(fs::read(&archive).unwrap(), b"damaged");
    drop(mapped);
    fs::remove_dir_all(dir).unwrap();
}

/// Another product clones a world twice from the layer it keeps, and each clone goes on in a layer
/// of its own that shares the kept file, apart from the other clone (ADR 37g4).
#[test]
fn a_product_forks_a_kept_layer_for_each_clone() {
    use poet_vm_image::layer::Capacity;
    let dir = std::env::temp_dir().join(format!("carboy-consumer-fork-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README"), "hello\n").unwrap();
    poet_vm_layer::snapshot(
        &poet_vm_layer::walk::DirSource::new(&project),
        &dir.join("p.img"),
    )
    .unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&dir.join("p.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let kept_path = dir.join("kept");
    let mut kept = poet_vm_layer::LayerFile::create(&kept_path, &image, cap, 8).unwrap();
    kept.apply(|l| l.mkdir(b"target", 0o755, 1)).unwrap();
    kept.flush_unsynced().unwrap();
    let mut clones = Vec::new();
    for name in ["a", "b"] {
        let (mut fork, _sharing) =
            poet_vm_layer::LayerFile::fork(&kept_path, &dir.join(name), &image, 8).unwrap();
        let path = format!("target/{name}");
        fork.apply(|l| l.create_file(path.as_bytes(), 0o644, 2))
            .unwrap();
        clones.push(fork);
    }
    for (fork, (mine, other)) in clones.iter_mut().zip([("a", "b"), ("b", "a")]) {
        let mine = format!("target/{mine}");
        let other = format!("target/{other}");
        assert!(fork.apply(|l| l.stat(mine.as_bytes())).is_ok());
        assert!(fork.apply(|l| l.stat(other.as_bytes())).is_err());
        assert!(fork.apply(|l| l.stat(b"target")).is_ok());
    }
    drop(clones);
    drop(kept);
    drop(mapped);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another product keeps the clones of a world as a tree of layers: it forks a branch for each
/// try, adopts the one that worked as the trunk, asks what to collect for a budget and discards
/// the rest (ADR e86t).
#[test]
fn a_product_keeps_its_tries_as_a_tree_adopts_one_and_collects_the_rest() {
    use poet_vm_image::layer::Capacity;
    let dir = std::env::temp_dir().join(format!("carboy-consumer-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README"), "hello\n").unwrap();
    poet_vm_layer::snapshot(
        &poet_vm_layer::walk::DirSource::new(&project),
        &dir.join("p.img"),
    )
    .unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&dir.join("p.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let tree = poet_vm_layer::LayerTree::open(&dir.join("layers"), &image).unwrap();
    let mut trunk = tree.create("start", cap, 8).unwrap();
    trunk.apply(|l| l.mkdir(b"target", 0o755, 1)).unwrap();
    trunk.flush().unwrap();
    drop(trunk);
    for name in ["try-1", "try-2", "try-3"] {
        let (mut branch, _sharing) = tree.fork("start", name, 8).unwrap();
        let path = format!("target/{name}");
        branch
            .apply(|l| l.create_file(path.as_bytes(), 0o644, 2))
            .unwrap();
        branch.flush().unwrap();
    }
    tree.adopt("try-2").unwrap();
    let plan = tree.collectable(0).unwrap();
    assert!(!plan.layers.contains(&"try-2".to_string()));
    for name in &plan.layers {
        tree.discard(name).unwrap();
    }
    assert_eq!(tree.trunk().unwrap().as_deref(), Some("try-2"));
    let left: Vec<String> = tree
        .usage()
        .unwrap()
        .layers
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(left, ["try-2"]);
    let mut trunk = tree.open_layer("try-2", 8).unwrap();
    assert!(trunk.apply(|l| l.stat(b"target/try-2")).is_ok());
    assert!(trunk.apply(|l| l.stat(b"target/try-1")).is_err());
    drop(trunk);
    drop(mapped);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another product that maps files from the image asks the layer which files a program has not
/// written, after it wrote others, and uses the image's own bytes for those (ADR w5ne).
#[test]
fn a_product_maps_the_images_bytes_of_a_file_the_program_did_not_write() {
    use poet_vm_image::layer::{Capacity, LayerView};
    let dir = std::env::temp_dir().join(format!("carboy-consumer-bytes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("project");
    std::fs::create_dir_all(project.join("lib")).unwrap();
    std::fs::write(project.join("lib/libtool.so"), vec![7u8; 40_000]).unwrap();
    std::fs::write(project.join("main.c"), "int main;\n").unwrap();
    poet_vm_layer::snapshot(
        &poet_vm_layer::walk::DirSource::new(&project),
        &dir.join("p.img"),
    )
    .unwrap();
    let mapped = poet_vm_layer::MappedImage::open(&dir.join("p.img")).unwrap();
    let image = mapped.image();
    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 16,
    };
    let mut layer = poet_vm_layer::LayerFile::create(&dir.join("layer"), &image, cap, 8).unwrap();
    layer.apply(|l| l.mkdir(b"out", 0o755, 1_000)).unwrap();
    layer
        .apply(|l| l.write(b"main.c", 0, b"int main(void);\n", 2_000))
        .unwrap();
    layer.flush().unwrap();
    let bytes = poet_vm_layer::read_layer_file(&dir.join("layer")).unwrap();
    let view = LayerView::open(&bytes, &image).unwrap();
    let lib = view.find_image_bytes(b"lib/libtool.so").unwrap().unwrap();
    assert_eq!(lib.len(), 40_000);
    let in_image = image
        .content(&image.find(b"lib/libtool.so").unwrap().unwrap())
        .unwrap();
    assert_eq!(
        lib.as_ptr(),
        in_image.as_ptr(),
        "the image's own bytes, not a copy"
    );
    assert_eq!(
        view.find_image_bytes(b"main.c").unwrap(),
        None,
        "written: read it through the layer"
    );
    drop(layer);
    drop(mapped);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Another product lets a program write into a folder without carboy, then asks what changed: it
/// keeps the line's image from before the run mapped, refreshes the line after it, and diffs the
/// two images. The refresh removes the old image's file; the mapping keeps it readable.
#[test]
fn a_product_asks_what_a_run_changed_in_a_folder() {
    let dir = std::env::temp_dir().join(format!("carboy-consumer-diff-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let project = dir.join("project");
    fs::create_dir_all(project.join("src/old")).unwrap();
    fs::write(project.join("src/lib.rs"), "pub fn a() {}\n").unwrap();
    fs::write(project.join("src/old/gone.rs"), "\n").unwrap();
    fs::write(project.join("README"), "hello\n").unwrap();
    fs::write(project.join("same"), "kept\n").unwrap();
    let source = poet_vm_layer::walk::DirSource::new(&project);
    let line = poet_vm_layer::Line::new(dir.join("line"));
    line.refresh(&source).unwrap();
    let before = line.current().unwrap().unwrap();

    // The run: an edit, a new file, a folder removed, a rename, and a rewrite of the same bytes.
    fs::write(project.join("src/lib.rs"), "pub fn b() {}\n").unwrap();
    fs::write(project.join("src/new.rs"), "\n").unwrap();
    fs::remove_dir_all(project.join("src/old")).unwrap();
    fs::rename(project.join("README"), project.join("README.md")).unwrap();
    fs::write(project.join("same"), "kept\n").unwrap();

    line.refresh(&source).unwrap();
    let after = line.current().unwrap().unwrap();
    // Nothing escapes staging until both the diff and the consumer's final read succeed.
    let mut changes = vec![("previous".to_string(), "written")];
    let collect = |published: &mut Vec<_>, finish: &dyn Fn(usize) -> std::io::Result<()>| {
        let mut staged = Vec::new();
        poet_vm_image::diff(&before.image(), &after.image(), &mut |path, change| {
            let what = match change {
                poet_vm_image::layer::Change::Removed => "removed",
                _ => "written",
            };
            staged.push((String::from_utf8_lossy(path).into_owned(), what));
        })
        .map_err(|e| std::io::Error::other(e.to_string()))?;
        finish(staged.len())?;
        *published = staged;
        Ok::<_, std::io::Error>(())
    };
    let failed = collect(&mut changes, &|count| {
        assert!(count >= 2);
        fs::read(project.join("not-present")).map(|_| ())
    });
    assert_eq!(
        failed.as_ref().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(changes, [("previous".to_string(), "written")]);
    collect(&mut changes, &|_| Ok(())).unwrap();
    changes.sort();
    assert_eq!(
        changes,
        vec![
            ("README".to_string(), "removed"),
            ("README.md".to_string(), "written"),
            ("src/lib.rs".to_string(), "written"),
            ("src/new.rs".to_string(), "written"),
            ("src/old".to_string(), "removed"),
            ("src/old/gone.rs".to_string(), "removed"),
        ]
    );
    // Windows does not delete a mapped file, so the mappings go first.
    drop(before);
    drop(after);
    fs::remove_dir_all(&dir).unwrap();
}

/// Another product checks a folder against a kept image by its digest, with no image written.
#[test]
fn a_product_takes_the_digest_of_a_folder_without_an_image() {
    let dir = std::env::temp_dir().join(format!("carboy-consumer-digest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let project = dir.join("project");
    fs::create_dir_all(project.join("bin")).unwrap();
    fs::write(project.join("bin/tool"), "#!/bin/sh\n").unwrap();
    let source = poet_vm_layer::walk::DirSource::new(&project);
    let digest = poet_vm_image::build::digest(&source).unwrap();
    let made = snapshot(&source, &dir.join("project.img")).unwrap();
    assert_eq!(digest, made.digest);
    assert_eq!(
        fs::read_dir(&dir).unwrap().count(),
        2,
        "only the image made here"
    );
    fs::remove_dir_all(&dir).unwrap();
}

/// Another product keeps named runs of its own bytes in a file of extents, checks the file once,
/// then reopens it by its layout alone and reads each run back by name.
#[test]
fn a_product_keeps_named_bytes_in_a_file_of_extents() {
    use poet_vm_layer::ExtentFile;
    let dir = std::env::temp_dir().join(format!("carboy-consumer-extents-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("state.ext");
    let memory = vec![0x5au8; 3 * poet_vm_image::PAGE as usize];
    let made = ExtentFile::write(&path, &[(0, b"registers"), (0x8000_0000, &memory)]).unwrap();
    let checked = ExtentFile::open(&path).unwrap();
    assert_eq!(checked.digest(), made.digest());
    let again = ExtentFile::open_unchecked(&path).unwrap();
    let extents = again.extents();
    let run = extents.find(0x8000_0000).expect("named");
    assert_eq!(
        run.offset % poet_vm_image::PAGE,
        0,
        "each run maps from the file"
    );
    assert_eq!(again.read(run).unwrap(), memory);
    assert_eq!(again.read(extents.find(0).unwrap()).unwrap(), b"registers");
    drop((made, checked, again));
    fs::remove_dir_all(&dir).unwrap();
}

/// A sandbox's world: a root folder and a toolchain folder, each packed once, placed in the world's
/// image with the project, their bytes left in their own images (ADR k7qa, shared images).
#[test]
fn a_product_composes_a_world_from_a_root_and_a_toolchain_without_copying_them() {
    use poet_vm_image::place::{ImageSource, Placed};

    let dir = std::env::temp_dir().join(format!("carboy-consumer-world-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (folder, file, bytes) in [
        ("root/bin", "sh", vec![1u8; 20_000]),
        ("rust/bin", "rustc", vec![2u8; 80_000]),
        ("project/src", "main.rs", b"fn main() {}\n".to_vec()),
    ] {
        fs::create_dir_all(dir.join(folder)).unwrap();
        fs::write(dir.join(folder).join(file), bytes).unwrap();
    }
    let pack = |name: &str| {
        let image = dir.join(format!("{name}.img"));
        snapshot(&poet_vm_layer::walk::DirSource::new(dir.join(name)), &image).unwrap();
        image
    };
    let (root_path, rust_path) = (pack("root"), pack("rust"));
    let (root_map, rust_map) = (
        MappedImage::open(&root_path).unwrap(),
        MappedImage::open(&rust_path).unwrap(),
    );
    let (root, rust) = (root_map.image(), rust_map.image());

    let (root_source, rust_source) = (ImageSource::new(&root, 0), ImageSource::new(&rust, 1));
    let project = poet_vm_layer::walk::DirSource::new(dir.join("project"));
    let world = Placed::new(&root_source)
        .at(b"toolchains/rust", &rust_source)
        .unwrap()
        .at(b"workspace", &project)
        .unwrap();
    let world_path = dir.join("world.img");
    let made = poet_vm_layer::snapshot_shared(&world, &[root, rust], &world_path, 2).unwrap();
    assert_eq!((made.files_shared, made.files_read), (2, 1));
    assert!(fs::metadata(&world_path).unwrap().len() < 80_000);

    let bytes = fs::read(&world_path).unwrap();
    let tables = poet_vm_image::Image::open_tables(&bytes).unwrap();
    let supplied = [&root_path];
    let missing = (0..tables.shared_count()).find(|&at| supplied.get(usize::from(at)).is_none());
    assert_eq!(missing, Some(1));
    assert_eq!(tables.shared_digest(missing.unwrap()), Some(rust.digest()));
    assert!(MappedImage::open_with(&world_path, None, &[&root_path]).is_err());
    let mapped = MappedImage::open_with(&world_path, None, &[&root_path, &rust_path]).unwrap();
    let image = mapped.image();
    let read = |path: &[u8]| {
        image
            .content(&image.find(path).unwrap().unwrap())
            .unwrap()
            .len()
    };
    assert_eq!(read(b"bin/sh"), 20_000);
    assert_eq!(read(b"toolchains/rust/bin/rustc"), 80_000);
    assert_eq!(read(b"workspace/src/main.rs"), 13);
    drop((mapped, root_map, rust_map));
    fs::remove_dir_all(&dir).unwrap();
}
