//! Deterministic seeded fuzzing of `belljar-image`'s untrusted binary parsing surfaces:
//! `Image::open`, `Image::open_tables`, `Image::open_on`, `Image::open_with`, `LayerView::open`,
//! `LayerView::verify`, `Layer::resume`, `Layer::rewind`, `FileHeader::read`, and `Extents::open`.

use std::sync::atomic::AtomicU64;

use belljar_image::extents::{self, Extents, HEADER as EXT_HEADER, ROW as EXT_ROW, write_head};
use belljar_image::layer::{Capacity, FileHeader, Layer, LayerLayout, LayerView};
use belljar_image::{DEFAULT_MISSES, Image, Last, ReadSet, resolve};
use belljar_testkit::image::{Cases, FakeTree, image_of};

fn random_bytes(cases: &mut Cases, max_len: usize) -> Vec<u8> {
    let len = cases.below(max_len as u64 + 1) as usize;
    (0..len).map(|_| cases.below(256) as u8).collect()
}

fn exercise_image(image: &Image<'_>) {
    let _ = image.verify();
    let _ = belljar_image::diff(image, image, &mut |_, _| {});
    let words = ReadSet::words_for(image.number_space().min(1 << 16));
    let bits: Vec<AtomicU64> = (0..words).map(|_| AtomicU64::new(0)).collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &misses);
    let mut buf = [0u8; 64];
    for n in 0..image.number_space().min(256) {
        let Ok(e) = image.entry(n) else { continue };
        let _ = image.find(e.path());
        let _ = image.content(&e);
        let _ = image.parent(&e);
        let _ = image.read_at(&e, 0, &mut buf);
        let _ = image.read_at(&e, u64::MAX, &mut buf);
        let _ = image.link_target(&e);
        let _ = image.data_range(&e);
        if let Ok(children) = image.list(&e) {
            for c in children.take(256) {
                let _ = c.map(|c| image.find_child(&e, c.name()));
            }
        }
        let _ = resolve(image, n, e.path(), Last::Follow, Some(&reads));
        let _ = resolve(image, n, b"../.././x", Last::NoFollow, Some(&reads));
    }
    let _: Vec<_> = reads.ranges(image).take(256).collect();
}

fn exercise_layer_bytes(layer_bytes: &[u8], base: &Image<'_>) {
    let _ = FileHeader::read(layer_bytes, base);
    if let Ok(view) = LayerView::open(layer_bytes, base) {
        let _ = view.verify();
        let _ = view.changes(&mut |_, _| {});
        let _ = view.stat(b"a.txt");
        let _ = view.stat(b"dir/nested.txt");
        let _ = view.stat(b"");
        let mut buf = [0u8; 64];
        let _ = view.read_at(b"a.txt", 0, &mut buf);
        let _ = view.read_at(b"a.txt", u64::MAX, &mut buf);
        let _ = view.read_link(b"sym");
        let _ = view.find_image_bytes(b"a.txt");
        let _ = view.list(b"", &mut |_, _| {});
        let _ = view.list(b"dir", &mut |_, _| {});
    }
}

#[test]
fn untrusted_image_and_layer_inputs_never_panic() {
    let mut cases = Cases::new(0xfeed_face);

    // Build a realistic valid base image and a populated layer + checkpoint + extents file.
    let mut tree = FakeTree::new();
    tree.folder(b"dir");
    tree.file(b"a.txt", b"alpha");
    tree.file(b"dir/nested.txt", b"nested file body");
    tree.symlink(b"sym", b"a.txt");
    let valid_image_bytes = image_of(&tree, 1);
    let valid_image = Image::open(&valid_image_bytes).expect("valid image");

    let cap = Capacity {
        entries: 64,
        path_bytes: 4096,
        extents: 64,
        data_pages: 32,
    };
    let total = LayerLayout::new(cap).expect("layout").total as usize;
    let mut valid_layer = vec![0u8; total];
    let mut checkpoint = Vec::new();
    {
        let mut layer = Layer::new(&mut valid_layer, &valid_image, cap, 16).expect("layer");
        layer
            .create_file(b"created.txt", 0o644, 100)
            .expect("create");
        layer
            .write(b"created.txt", 0, b"hello layer", 101)
            .expect("write");
        layer.mkdir(b"sub", 0o755, 102).expect("mkdir");
        layer.create_file(b"sub/big.bin", 0o644, 103).expect("big");
        layer
            .write(b"sub/big.bin", 0, &vec![0x5a; 20_000], 104)
            .expect("big write");
        layer.symlink(b"sub/l", b"../a.txt", 105).expect("symlink");
        layer.remove(b"a.txt").expect("remove");
        checkpoint.resize(layer.checkpoint_len(), 0);
        layer.checkpoint(&mut checkpoint).expect("checkpoint");
    }

    let mut valid_extents_head = vec![0u8; EXT_HEADER + 2 * EXT_ROW];
    let ext_len = write_head(
        &mut valid_extents_head,
        &[(1, 128), (42, 4096)],
        &[0x11; 32],
    )
    .expect("extents head");

    // 1. Completely arbitrary bytes into Image, LayerView, FileHeader, and Extents parsers.
    for _ in 0..800 {
        let raw = random_bytes(&mut cases, 4096);
        if let Ok(img) = Image::open(&raw) {
            exercise_image(&img);
        }
        if let Ok(img) = Image::open_tables(&raw) {
            exercise_image(&img);
        }
        if let Ok(img) = Image::open_on(&raw, &valid_image) {
            exercise_image(&img);
        }
        if let Ok(img) = Image::open_with(&raw, Some(&valid_image), &[valid_image]) {
            exercise_image(&img);
        }
        exercise_layer_bytes(&raw, &valid_image);
        if let Ok(head) = extents::head_len(&raw)
            && let Some(slice) = raw.get(..head)
            && let Ok(ext) = Extents::open(slice, raw.len() as u64)
        {
            for e in ext.iter().take(128) {
                let _ = ext.find(e.name);
            }
        }
    }

    // 2. Structure-aware mutations of a valid image.
    for _ in 0..400 {
        let damaged = cases.damage(&valid_image_bytes);
        if let Ok(img) = Image::open(&damaged) {
            exercise_image(&img);
        }
        if let Ok(img) = Image::open_tables(&damaged) {
            exercise_image(&img);
        }
    }

    // 3. Structure-aware mutations of a valid layer and checkpoint (including Layer::resume & rewind).
    for _ in 0..300 {
        let mut damaged_layer = cases.damage(&valid_layer);
        exercise_layer_bytes(&damaged_layer, &valid_image);
        let _ = Layer::resume(&mut damaged_layer, &valid_image, 16);

        let damaged_cp = cases.damage(&checkpoint);
        let mut fresh_layer = valid_layer.clone();
        if let Ok(mut resumed) = Layer::resume(&mut fresh_layer, &valid_image, 16) {
            let _ = resumed.rewind(&damaged_cp);
        }
    }

    // 4. Structure-aware mutations of a valid extents header.
    for _ in 0..400 {
        let damaged = cases.damage(&valid_extents_head);
        let _ = extents::head_len(&damaged);
        for file_len in [0, damaged.len() as u64, ext_len, u64::MAX] {
            if let Ok(ext) = Extents::open(&damaged, file_len) {
                for e in ext.iter().take(128) {
                    let _ = ext.find(e.name);
                }
            }
        }
    }
}
