//! Shared images (ADR kpw8): a world's image places whole images, a root and a toolchain, at paths
//! and keeps their files' bytes in them; the world maps them with it and sees one tree. Runs on
//! macOS on Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Error, Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_image::place::{ImageSource, Placed};
use poet_vm_layer::MappedImage;
use poet_vm_testkit::image::FakeTree;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// 256 KiB of a pattern no page repeats, so a page read from the wrong place shows.
fn big() -> Vec<u8> {
    (0..256u32 << 10).map(|i| (i ^ (i >> 9)) as u8).collect()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bj-shared-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

fn write_image(dir: &Path, name: &str, tree: &FakeTree) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, poet_vm_testkit::image::image_of(tree, 1)).expect("write image");
    path
}

/// The parts of a world: a root with `cat`, a toolchain with a large file and its own `cat`, and
/// the world's image, which places the toolchain at `/toolchains/pack` and adds a project file,
/// keeping the root's and the toolchain's bytes in their images.
struct Parts {
    root: PathBuf,
    pack: PathBuf,
    world: PathBuf,
}

fn parts(dir: &Path) -> Parts {
    let mut root = FakeTree::new();
    root.file(b"bin/cat", poet_vm_testkit::CAT)
        .set_mode(b"bin/cat", 0o755)
        .file(b"etc/hostname", b"world\n")
        .file(b"README.md", b"hello\n");
    let mut pack = FakeTree::new();
    pack.file(b"bin/cat", poet_vm_testkit::CAT)
        .set_mode(b"bin/cat", 0o755)
        .file(b"data/big.bin", &big());
    let mut project = FakeTree::new();
    project.file(b"main.c", b"int main(void) { return 0; }\n");
    let (root_path, pack_path) = (
        write_image(dir, "root.img", &root),
        write_image(dir, "pack.img", &pack),
    );
    let (root_map, pack_map) = (
        MappedImage::open(&root_path).expect("the root"),
        MappedImage::open(&pack_path).expect("the pack"),
    );
    let (root_image, pack_image) = (root_map.image(), pack_map.image());
    let (root_source, pack_source) = (
        ImageSource::new(&root_image, 0),
        ImageSource::new(&pack_image, 1),
    );
    let placed = Placed::new(&root_source)
        .at(b"toolchains/pack", &pack_source)
        .expect("the pack placed")
        .at(b"workspace", &project)
        .expect("the project placed");
    let world = dir.join("world.img");
    poet_vm_layer::snapshot_shared(&placed, &[root_image, pack_image], &world, 1)
        .expect("the world's image");
    assert!(
        std::fs::metadata(&world).unwrap().len() < big().len() as u64,
        "the large file's bytes stay in the pack's image"
    );
    Parts {
        root: root_path,
        pack: pack_path,
        world,
    }
}

/// A world whose image places a root and a toolchain as shared images runs the root's program,
/// the toolchain's program, reads the toolchain's large file whole and maps its pages, and a
/// second world maps the same images again unchanged.
#[test]
fn a_world_sees_one_tree_from_its_image_and_its_shared_images() {
    let _turn = turn();
    let dir = scratch("tree");
    let p = parts(&dir);
    let mut platform = HvfPlatform::new().expect("the platform");
    let run = |program: &[u8], path: &str| {
        World::at(program.to_vec())
            .args(vec![b"cat".to_vec(), path.as_bytes().to_vec()])
            .image(&p.world)
            .shared(&p.root)
            .shared(&p.pack)
    };
    for _ in 0..2 {
        let out = platform
            .run(&run(b"/bin/cat", "/etc/hostname"))
            .expect("the world runs");
        assert_eq!((out.status, out.output.as_slice()), (0, &b"world\n"[..]));
    }
    let out = platform
        .run(&run(b"/toolchains/pack/bin/cat", "/workspace/main.c"))
        .expect("the toolchain's program runs");
    assert_eq!(out.output, b"int main(void) { return 0; }\n");
    let out = platform
        .run(&run(b"/bin/cat", "/toolchains/pack/data/big.bin"))
        .expect("the world runs");
    assert_eq!(out.status, 0);
    assert!(
        out.output == big(),
        "the large file comes whole from the pack"
    );
    let mapped = World::new(poet_vm_testkit::MAP_FILES.to_vec())
        .args(vec![b"map_files".to_vec(), b"map".to_vec()])
        .dir(b"/toolchains/pack/data".to_vec())
        .image(&p.world)
        .shared(&p.root)
        .shared(&p.pack);
    let out = platform.run(&mapped).expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    let _ = std::fs::remove_dir_all(&dir);
}

/// An image that keeps data in shared images is refused before anything runs when they are not
/// all given, are given out of order, or another is given; an image that names none is refused
/// when given one.
#[test]
fn an_image_not_given_its_shared_images_in_order_is_refused() {
    let _turn = turn();
    let dir = scratch("refused");
    let p = parts(&dir);
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = |image: &Path, shared: &[&PathBuf]| {
        let mut w = World::at(b"/bin/cat".to_vec())
            .args(vec![b"cat".to_vec(), b"/etc/hostname".to_vec()])
            .image(image);
        for s in shared {
            w = w.shared(s);
        }
        w
    };
    for given in [
        vec![],
        vec![&p.root],
        vec![&p.pack, &p.root],
        vec![&p.root, &p.root],
        vec![&p.root, &p.pack, &p.pack],
    ] {
        match platform.run(&world(&p.world, &given)) {
            Err(Error::ImageSharedMismatch { path }) => assert_eq!(path, p.world),
            got => panic!("not refused for its shared images ({given:?}): {got:?}"),
        }
    }
    match platform.run(&world(&p.root, &[&p.pack])) {
        Err(Error::ImageSharedMismatch { path }) => assert_eq!(path, p.root),
        got => panic!("an image that names none, given one: {got:?}"),
    }
    let out = platform
        .run(&world(&p.world, &[&p.root, &p.pack]))
        .expect("given in order, it runs");
    assert_eq!(out.output, b"world\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A world over shared images writes a layer, and the next world goes on from that layer over the
/// same images and reads the toolchain's file under it.
#[test]
fn a_layer_over_shared_images_goes_on_in_the_next_world() {
    let _turn = turn();
    let dir = scratch("layer");
    let p = parts(&dir);
    let layer = dir.join("run.layer");
    let mut platform = HvfPlatform::new().expect("the platform");
    let wrote = World::new(poet_vm_testkit::WRITE_TREE.to_vec())
        .image(&p.world)
        .shared(&p.root)
        .shared(&p.pack)
        .layer(&layer);
    let out = platform.run(&wrote).expect("the world runs with a layer");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    assert!(layer.exists(), "the layer is written");
    let cat = |path: &str| {
        World::at(b"/toolchains/pack/bin/cat".to_vec())
            .args(vec![b"cat".to_vec(), path.as_bytes().to_vec()])
            .image(&p.world)
            .shared(&p.root)
            .shared(&p.pack)
            .resume_layer(&layer)
    };
    let out = platform
        .run(&cat("/out/greeting.txt"))
        .expect("the world goes on from the layer");
    assert_eq!(out.output, b"hello, layer\nagain\n");
    let again = cat("/toolchains/pack/data/big.bin");
    let out = platform.run(&again).expect("the next world goes on");
    assert!(out.output == big());
    let _ = std::fs::remove_dir_all(&dir);
}

/// A snapshot over shared pack images clones cleanly and lets clones read pack files that the
/// parent never touched, while keeping pack bytes mapped directly from the shared pack file.
#[test]
fn a_clone_over_shared_pack_images_reads_unread_pack_files_without_duplicating_them() {
    let _turn = turn();
    let dir = scratch("shared-clone");
    let p = parts(&dir);
    let snap_path = dir.join("warm.snapshot");
    let mut platform = HvfPlatform::new().expect("the platform");
    let warm = World::new(poet_vm_testkit::PAUSE.to_vec())
        .args(vec![b"pause".to_vec(), b"2".to_vec()])
        .image(&p.world)
        .shared(&p.root)
        .shared(&p.pack);
    let snap = platform
        .snapshot(&warm, &snap_path)
        .expect("snapshot over shared pack images");
    assert_eq!(String::from_utf8_lossy(&snap.output), "ready 2\n");

    let clone = |input: &[u8]| {
        World::clone_of(&snap_path)
            .checked(snap.checked)
            .image(&p.world)
            .shared(&p.root)
            .shared(&p.pack)
            .input(input.to_vec())
    };
    let out1 = platform.run(&clone(b"r f")).expect("clone 1 reads image");
    let out2 = platform
        .run(&clone(b"w 1 r f"))
        .expect("clone 2 writes + reads image");
    assert_eq!(out1.status, 0);
    assert_eq!(out2.status, 0);
    assert_ne!(out1.output, out2.output);
    let _ = std::fs::remove_dir_all(&dir);
}
