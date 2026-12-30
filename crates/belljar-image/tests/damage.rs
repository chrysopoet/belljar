//! The reader on damaged images, and the diff of two images: whatever the bytes, it answers with a
//! value and never panics (ADR k7qa). cargo-fuzz is not installed on the developer's machine, so this is the
//! fuzz test: images of generated trees, changed and cut at generated places. A short run is in the
//! normal suite; the long one is ignored and runs in the local 30-minute group.

use std::sync::atomic::AtomicU64;

use belljar_image::build::{Previous, Refresh, refresh_with, snapshot_shared};
use belljar_image::place::{ImageSource, Placed};
use belljar_image::{Image, Last, ReadSet, resolve};
use belljar_testkit::image::{Cases, MemSink, Node, image_of};

/// Reads everything a reader can reach in `bytes`, by every way in.
fn read_everything(bytes: &[u8]) {
    let Ok(image) = Image::open(bytes) else {
        return;
    };
    read_image(&image);
}

/// Reads a delta image on its base: damage to the delta never makes the reader panic.
fn read_on_base(bytes: &[u8], base: &[u8]) {
    let base = Image::open(base).expect("an undamaged base");
    if let Ok(image) = Image::open_on(bytes, &base) {
        read_image(&image);
        // The diff of the line's two images, both ways: damage is an error, never a panic.
        let _ = belljar_image::diff(&base, &image, &mut |_, _| {});
        let _ = belljar_image::diff(&image, &base, &mut |_, _| {});
    }
}

/// Reads an image that takes files from `shared` placed in it: damage never makes the reader panic.
fn read_with_shared(bytes: &[u8], shared: &[u8]) {
    let shared = Image::open(shared).expect("an undamaged shared image");
    if let Ok(image) = Image::open_with(bytes, None, &[shared]) {
        read_image(&image);
        let _ = belljar_image::diff(&shared, &image, &mut |_, _| {});
    }
    // Without its shared image, or with another, it is refused or read with errors.
    if let Ok(image) = Image::open(bytes) {
        read_image(&image);
    }
}

fn read_image(image: &Image<'_>) {
    let verified = image.verify().is_ok();
    let _ = belljar_image::diff(image, image, &mut |_, _| {});
    let words = ReadSet::words_for(image.number_space().min(1 << 20));
    let bits: Vec<AtomicU64> = (0..words).map(|_| AtomicU64::new(0)).collect();
    let room: Vec<AtomicU64> = (0..16).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &room);
    let mut buf = [0u8; 64];
    for n in 0..image.number_space().min(4096) {
        let Ok(e) = image.entry(n) else { continue };
        let _ = image.find(e.path());
        let _ = image.content(&e);
        let _ = image.parent(&e);
        let _ = image.read_at(&e, 3, &mut buf);
        let _ = image.link_target(&e);
        if let Ok(children) = image.list(&e) {
            for c in children.take(4096) {
                let _ = c.map(|c| image.find_child(&e, c.name()));
            }
        }
        let _ = resolve(image, n, e.path(), Last::Follow, Some(&reads));
        let _ = resolve(image, n, b"../x/./y", Last::NoFollow, Some(&reads));
    }
    let _: Vec<_> = reads.ranges(image).take(4096).collect();
    if verified {
        // A verified image answers every listed entry without a damaged error.
        for n in 0..image.number_space() {
            if let Ok(e) = image.entry(n) {
                image.parent(&e).expect("parent of a verified entry");
            }
        }
    }
}

fn run(seed: u64, images: usize, damages: usize) {
    let mut cases = Cases::new(seed);
    for _ in 0..images {
        let mut tree = cases.tree(60);
        tree.modified = (1_000_000, 0);
        let bytes = image_of(&tree, 1);
        read_everything(&bytes);
        for _ in 0..damages {
            read_everything(&cases.damage(&bytes));
        }
        // That image placed in another, its files shared.
        {
            let shared = Image::open(&bytes).unwrap();
            let source = ImageSource::new(&shared, 0);
            let mut own = cases.tree(10);
            own.modified = (1_000_000, 0);
            if let Ok(placed) = Placed::new(&own).at(b"placed/here", &source) {
                let sink = MemSink::new();
                if snapshot_shared(&placed, &[shared], &sink, 1).is_ok() {
                    let composed = sink.into_bytes();
                    read_with_shared(&composed, &bytes);
                    for _ in 0..damages / 2 {
                        read_with_shared(&cases.damage(&composed), &bytes);
                    }
                }
            }
        }
        // A delta on that image: one file changed, the rest left in the base.
        let Some(path) = tree
            .nodes()
            .iter()
            .find(|(_, n)| matches!(n, Node::File(..)))
            .map(|(p, _)| p.clone())
        else {
            continue;
        };
        tree.file(&path, b"changed");
        let base = Image::open(&bytes).unwrap();
        let sink = MemSink::new();
        let previous = Previous {
            image: &base,
            written: (2_000_000, 0),
        };
        if let Ok(Refresh::Made(_)) = refresh_with(previous, &tree, &sink, 1) {
            let delta = sink.into_bytes();
            read_on_base(&delta, &bytes);
            for _ in 0..damages / 2 {
                read_on_base(&cases.damage(&delta), &bytes);
            }
        }
    }
}

#[test]
fn damaged_images_never_make_the_reader_panic() {
    run(5, 40, 50);
}

/// The local 30-minute group: `cargo test -p carboy --release --test damage -- --ignored`.
#[test]
#[ignore = "long fuzz run, in the local 30-minute group"]
fn damaged_images_never_make_the_reader_panic_long() {
    for seed in 100..140 {
        run(seed, 100, 400);
    }
}
