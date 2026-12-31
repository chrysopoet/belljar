//! A world that writes a layer: a program writes a tree, the layer's file holds what it
//! did, a run that fails leaves no file, and a write past the layer's budget spills to the file and
//! is mapped back, so the spilled pages stop costing the process memory. One VM per process, so
//! the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Error, Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_image::layer::{Change, LayerView};

static TURN: Mutex<()> = Mutex::new(());
static SEEN: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn probe(step: &'static str, bytes: u64) {
    SEEN.lock().unwrap().push((step, bytes));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-layer-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn image(dir: &Path) -> PathBuf {
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = dir.join("tree.img");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn changes(layer: &Path, image: &Path) -> Vec<(String, String)> {
    let bytes = poet_vm_layer::read_layer_file(layer).expect("the layer file");
    let mapped = poet_vm_layer::MappedImage::open(image).expect("the image");
    let img = mapped.image();
    let view = LayerView::open(&bytes, &img).expect("a layer over the image");
    view.verify().expect("a whole layer");
    let mut out = Vec::new();
    view.changes(&mut |p, c| {
        let what = match c {
            Change::File { size, .. } => {
                let mut b = vec![0u8; size as usize];
                view.read_at(p, 0, &mut b).unwrap();
                format!("file {}", String::from_utf8_lossy(&b))
            }
            Change::Folder { .. } => "folder".into(),
            Change::Symlink { target, .. } => format!("link {}", String::from_utf8_lossy(target)),
            Change::Node { kind, mode, .. } => format!("node {kind:?} {:o}", mode & 0o7777),
            Change::Removed => "removed".into(),
        };
        out.push((String::from_utf8_lossy(p).into_owned(), what));
    })
    .unwrap();
    out.sort();
    out
}

#[test]
fn compact_layers_clear_reused_blocks_and_resume_with_original_files() {
    let _turn = turn();
    let dir = scratch("compact");
    let img = image(&dir);
    let mut platform = HvfPlatform::new().unwrap().with_compact_build();
    let heap = World::new(poet_vm_testkit::HEAP_RELEASE.to_vec())
        .args(vec![b"release".to_vec(), b"0".to_vec()])
        .image(&img)
        .layer(dir.join("heap.layer"));
    assert_eq!(platform.run(&heap).unwrap().status, 0);
    let layer = dir.join("writer.layer");
    let write = World::new(poet_vm_testkit::WRITE_TREE.to_vec())
        .image(&img)
        .layer(&layer);
    assert_eq!(platform.run(&write).unwrap().status, 0);
    let read = World::new(poet_vm_testkit::CAT.to_vec())
        .args(vec![b"cat".to_vec(), b"out/greeting.txt".to_vec()])
        .image(&img)
        .resume_layer(&layer);
    let result = platform.run(&read).unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(result.output, b"hello, layer\nagain\n");
    drop(platform);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_program_writes_a_tree_and_the_layer_file_holds_it() {
    let _turn = turn();
    let dir = scratch("tree");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let world = World::new(poet_vm_testkit::WRITE_TREE.to_vec())
        .image(&img)
        .layer(&layer);
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert!(!text.contains("FAIL"), "{text}");
    assert_eq!(out.spills, 0);
    drop(platform);
    assert_eq!(
        changes(&layer, &img),
        vec![
            ("README.md".into(), "file HELLO".into()),
            ("link".into(), "link /out/greeting.txt".into()),
            ("out".into(), "folder".into()),
            (
                "out/greeting.txt".into(),
                "file hello, layer\nagain\n".into()
            ),
            ("out/pipe".into(), "node Fifo 640".into()),
            ("out/sock".into(), "node Socket 755".into()),
        ]
    );
    // The image the world wrote over is unchanged.
    let mapped = poet_vm_layer::MappedImage::open(&img).unwrap();
    let image = mapped.image();
    let e = image.find(b"README.md").unwrap().unwrap();
    assert_eq!(image.content(&e).unwrap(), b"hello\n");
    let files = poet_vm_hvf::call::files(&world, &out).unwrap();
    assert_eq!(files.stop(), poet_vm::call::Stop::Exit(0));
    assert_eq!(files.reads(), out.reads);
    assert_eq!(files.writes(), Some(6));
    assert!(files.complete_for(Some(image.digest())));
    assert!(!files.complete_for(None));
    let mut truncated = out.clone();
    truncated.reads.incomplete = true;
    let partial = poet_vm_hvf::call::files(&world, &truncated).unwrap();
    assert!(!partial.complete_for(Some(image.digest())));
    let mut changed = poet_vm_testkit::image::FakeTree::new();
    changed.file(b"README.md", b"other\n");
    let path = dir.join("refreshed.img");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&changed, 2)).unwrap();
    let fresh = poet_vm_layer::MappedImage::open(&path).unwrap();
    fresh.image().verify().unwrap();
    assert!(!files.complete_for(Some(fresh.image().digest())));
    assert!(poet_vm_hvf::call::files(&world.resume_layer(&layer), &out).is_none());
}

#[test]
fn a_fifo_made_in_the_layer_joins_two_processes_that_open_it_at_its_path() {
    let _turn = turn();
    let dir = scratch("fifo");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(
            &World::new(poet_vm_testkit::FIFO.to_vec())
                .image(&img)
                .layer(&layer),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert!(!text.contains("FAIL"), "{text}");
    assert!(
        text.contains("open to read waits for the writer ok"),
        "{text}"
    );
}

#[test]
fn a_sealed_world_refuses_the_writes() {
    let _turn = turn();
    let dir = scratch("sealed");
    let img = image(&dir);
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(&World::new(poet_vm_testkit::WRITE_TREE.to_vec()).image(&img))
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert!(text.contains("mkdir FAIL"), "{text}");
    assert_ne!(out.status, 0);
}

#[test]
fn a_read_only_path_refuses_the_writes_under_it_and_the_next_world_has_none() {
    let _turn = turn();
    let dir = scratch("read-only");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&img)
                .layer(&layer)
                .read_only(vec![b"/out/".to_vec()]),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert!(text.contains("mkdir FAIL"), "{text}");
    assert_ne!(out.status, 0, "{text}");
    let written = changes(&layer, &img);
    assert!(
        written.iter().all(|(path, _)| !path.starts_with("out")),
        "{written:?}"
    );
    assert!(
        written.iter().any(|(path, _)| path == "README.md"),
        "the rest of the layer takes changes: {written:?}"
    );
    // The same platform's next world has no read-only path left over.
    let again = dir.join("again.layer");
    let out = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&img)
                .layer(&again),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    let err = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&img)
                .layer(dir.join("refused.layer"))
                .read_only(vec![b"/ok".to_vec(), b"out".to_vec()]),
        )
        .expect_err("a relative path is refused");
    assert!(
        matches!(&err, Error::ReadOnlyPathRefused { path } if path == "out"),
        "{err:?}"
    );
    let long = vec![b'a'; poet_vm_linux::read_only::MAX];
    let err = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&img)
                .read_only(vec![[b"/".as_slice(), &long].concat()]),
        )
        .expect_err("a list too long is refused");
    assert!(
        matches!(&err, Error::ReadOnlyPathRefused { path } if path.is_empty()),
        "{err:?}"
    );
}

#[test]
fn a_run_that_fails_leaves_no_layer_file() {
    let _turn = turn();
    let dir = scratch("failed");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let err = platform
        .run(
            &World::new(poet_vm_testkit::UNKNOWN_CALL.to_vec())
                .image(&img)
                .layer(&layer),
        )
        .expect_err("the call is refused");
    assert!(matches!(err, Error::UnknownCall { nr: 1000 }), "{err:?}");
    assert!(!layer.exists(), "no layer file after a failed run");
}

/// 80 MiB written through a budget of 64 MiB spills, every byte
/// reads back the same, and each spilled range costs the process under 1 MiB once it is mapped
/// back from the file.
#[test]
fn a_write_past_the_budget_spills_and_the_spilled_pages_cost_no_memory() {
    let _turn = turn();
    let dir = scratch("spill");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    SEEN.lock().unwrap().clear();
    let mut platform = HvfPlatform::new()
        .expect("the hypervisor")
        .with_footprint_probe(probe);
    let out = platform
        .run(
            &World::new(poet_vm_testkit::SPILL_BIG.to_vec())
                .args(vec![b"spill_big".to_vec(), b"80".to_vec()])
                .image(&img)
                .layer(&layer),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output).into_owned();
    assert_eq!(out.status, 0, "{text}");
    assert!(text.contains("wrote=83886080 checked=83886080"), "{text}");
    assert!(out.spills >= 1, "80 MiB through 64 MiB in memory spills");
    drop(platform);
    let seen = SEEN.lock().unwrap().clone();
    let spills: Vec<(u64, u64)> = seen
        .windows(2)
        .filter(|w| w[0].0 == "before-spill" && w[1].0 == "spilled")
        .map(|w| (w[0].1, w[1].1))
        .collect();
    assert_eq!(spills.len() as u64, out.spills);
    for (before, after) in &spills {
        let freed = before.saturating_sub(*after);
        eprintln!(
            "spill: footprint {before} -> {after}, freed {} MiB",
            freed >> 20
        );
    }
    // One spill of nearly the whole budget: pages the guest wrote, charged until the spill. Once
    // mapped back from the file they cost under 1 MiB.
    assert_eq!(out.spills, 1);
    assert!(
        out.spilled_bytes >= 60 << 20,
        "spilled {} bytes",
        out.spilled_bytes
    );
    let (before, after) = spills[0];
    let freed = before.saturating_sub(after);
    let left = out.spilled_bytes.saturating_sub(freed);
    eprintln!(
        "spilled {} bytes; {left} bytes of them still charged",
        out.spilled_bytes
    );
    assert!(
        left < 1 << 20,
        "the spilled range costs {left} bytes after the spill"
    );
    let changed = changes_sizes(&layer, &img);
    assert_eq!(changed, vec![("big.bin".to_string(), 80u64 << 20)]);
}

fn changes_sizes(layer: &Path, image: &Path) -> Vec<(String, u64)> {
    let bytes = poet_vm_layer::read_layer_file(layer).expect("the layer file");
    let mapped = poet_vm_layer::MappedImage::open(image).expect("the image");
    let img = mapped.image();
    let view = LayerView::open(&bytes, &img).expect("a layer over the image");
    view.verify().expect("a whole layer");
    let mut out = Vec::new();
    view.changes(&mut |p, c| {
        if let Change::File { size, .. } = c {
            // Every byte the program wrote, read back from the file.
            let mut b = vec![0u8; size as usize];
            assert_eq!(view.read_at(p, 0, &mut b).unwrap() as u64, size);
            for (i, &x) in b.iter().enumerate().step_by(4093) {
                assert_eq!(x, ((i as u64 * 2654435761u64) >> 13) as u8, "byte {i}");
            }
            out.push((String::from_utf8_lossy(p).into_owned(), size));
        }
    })
    .unwrap();
    out
}

/// A world's layer holds more than 512 MiB of data, as a toolchain's install writes: 1 GiB written
/// through the spills, read back whole, and in the layer's file once the run ends (ADR rncn).
#[test]
fn a_world_writes_a_gib_through_its_layer_and_reads_it_back() {
    let _turn = turn();
    let dir = scratch("gib");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let out = platform
        .run(
            &World::new(poet_vm_testkit::SPILL_BIG.to_vec())
                .args(vec![b"spill_big".to_vec(), b"1024".to_vec()])
                .image(&img)
                .layer(&layer),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output).into_owned();
    assert_eq!(out.status, 0, "{text}");
    assert!(
        text.contains("wrote=1073741824 checked=1073741824"),
        "{text}"
    );
    // The pages still in memory at the end are written by the flush, not spilled.
    assert!(
        out.spilled_bytes > (1 << 30) - (64 << 20),
        "{}",
        out.spilled_bytes
    );
    drop(platform);
    let sizes: Vec<_> = changes_sizes(&layer, &img);
    assert_eq!(sizes, vec![("big.bin".to_string(), 1u64 << 30)]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A world goes on from an earlier run's layer: it reads that run's writes, adds its own to the
/// same file, spills past its budget, and a later world sees both; a run that fails leaves the
/// file as it was (ADR rncn).
#[test]
fn a_world_goes_on_from_an_earlier_runs_layer() {
    let _turn = turn();
    let dir = scratch("resume");
    let img = image(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let first = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&img)
                .layer(&layer),
        )
        .expect("the first world runs");
    assert_eq!(
        first.status,
        0,
        "{}",
        String::from_utf8_lossy(&first.output)
    );
    let earlier = changes(&layer, &img);
    // A world that only reads sees the earlier run's files.
    let cat = |path: &str| {
        World::new(poet_vm_testkit::CAT.to_vec())
            .args(vec![b"cat".to_vec(), path.as_bytes().to_vec()])
            .image(&img)
            .resume_layer(&layer)
    };
    let read = platform
        .run(&cat("out/greeting.txt"))
        .expect("the reader runs");
    assert_eq!(read.status, 0);
    assert_eq!(read.output, b"hello, layer\nagain\n");
    let read = platform.run(&cat("README.md")).expect("the reader runs");
    assert_eq!(read.output, b"HELLO");
    assert_eq!(changes(&layer, &img), earlier, "a reader changes nothing");
    // A world that writes past its budget adds to the same layer.
    let wrote = platform
        .run(
            &World::new(poet_vm_testkit::SPILL_BIG.to_vec())
                .args(vec![b"spill_big".to_vec(), b"80".to_vec()])
                .image(&img)
                .resume_layer(&layer),
        )
        .expect("the writer runs");
    assert_eq!(
        wrote.status,
        0,
        "{}",
        String::from_utf8_lossy(&wrote.output)
    );
    assert!(wrote.spills >= 1);
    let paths = |layer: &Path| -> Vec<String> {
        changes(layer, &img).into_iter().map(|(p, _)| p).collect()
    };
    let mut want: Vec<String> = earlier.iter().map(|(p, _)| p.clone()).collect();
    want.push("big.bin".into());
    want.sort();
    assert_eq!(
        paths(&layer),
        want,
        "the earlier run's changes and this one's"
    );
    let kept = std::fs::read(&layer).expect("the layer");
    // A run that fails leaves the layer as it was, and a later world still reads it.
    let failed = platform.run(
        &World::new(poet_vm_testkit::FAULT.to_vec())
            .image(&img)
            .resume_layer(&layer),
    );
    assert!(failed.is_err(), "{failed:?}");
    assert!(layer.exists(), "the earlier layer stays");
    assert_eq!(paths(&layer), want, "as it was before the run that failed");
    let header = poet_vm_image::PAGE as usize;
    assert_eq!(&std::fs::read(&layer).unwrap()[..header], &kept[..header]);
    let read = platform
        .run(&cat("out/greeting.txt"))
        .expect("the reader runs");
    assert_eq!(read.output, b"hello, layer\nagain\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A layer to go on from that is not there, is not a layer, or is over another image is refused
/// before the run, and the file is left as it was.
#[test]
fn a_layer_to_go_on_from_is_refused_unless_it_is_over_the_image() {
    let _turn = turn();
    let dir = scratch("resume-refused");
    let img = image(&dir);
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let run = |platform: &mut HvfPlatform, image: &Path, layer: &Path| {
        platform.run(
            &World::new(poet_vm_testkit::EXIT_STATUS.to_vec())
                .image(image)
                .resume_layer(layer),
        )
    };
    let missing = dir.join("missing.layer");
    assert!(matches!(
        run(&mut platform, &img, &missing),
        Err(Error::LayerRefused { path }) if path == missing
    ));
    assert!(!missing.exists());
    let junk = dir.join("junk.layer");
    std::fs::write(&junk, b"not a layer").unwrap();
    assert!(matches!(
        run(&mut platform, &img, &junk),
        Err(Error::LayerRefused { .. })
    ));
    assert_eq!(std::fs::read(&junk).unwrap(), b"not a layer");
    // A layer over another image.
    let other_dir = dir.join("other");
    std::fs::create_dir_all(&other_dir).unwrap();
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"OTHER.md", b"other\n");
    let other = other_dir.join("tree.img");
    std::fs::write(&other, poet_vm_testkit::image::image_of(&tree, 1)).unwrap();
    let theirs = dir.join("theirs.layer");
    let out = platform
        .run(
            &World::new(poet_vm_testkit::WRITE_TREE.to_vec())
                .image(&other)
                .layer(&theirs),
        )
        .expect("the other world runs");
    let _ = out;
    let before = std::fs::read(&theirs).unwrap();
    assert!(matches!(
        run(&mut platform, &img, &theirs),
        Err(Error::LayerRefused { .. })
    ));
    assert_eq!(std::fs::read(&theirs).unwrap(), before);
    // The platform runs the next world as before.
    let ok = platform
        .run(&World::new(poet_vm_testkit::EXIT_STATUS.to_vec()).image(&img))
        .expect("the next world runs");
    let _ = ok;
    let _ = std::fs::remove_dir_all(&dir);
}
