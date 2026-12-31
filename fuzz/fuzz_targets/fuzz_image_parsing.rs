#![no_main]

use std::sync::atomic::AtomicU64;

use poet_vm_image::extents::{self, Extents};
use poet_vm_image::layer::{FileHeader, LayerView};
use poet_vm_image::{Image, Last, ReadSet, resolve};
use libfuzzer_sys::fuzz_target;

fn exercise_image(image: &Image<'_>) {
    let _ = image.verify();
    let _ = poet_vm_image::diff(image, image, &mut |_, _| {});
    let words = ReadSet::words_for(image.number_space().min(1 << 16));
    let bits: Vec<AtomicU64> = (0..words).map(|_| AtomicU64::new(0)).collect();
    let misses: Vec<AtomicU64> = (0..16).map(|_| AtomicU64::new(0)).collect();
    let reads = ReadSet::new(&bits, &misses);
    let mut buf = [0u8; 64];
    for n in 0..image.number_space().min(512) {
        let Ok(e) = image.entry(n) else { continue };
        let _ = image.find(e.path());
        let _ = image.content(&e);
        let _ = image.parent(&e);
        let _ = image.read_at(&e, 0, &mut buf);
        let _ = image.link_target(&e);
        if let Ok(children) = image.list(&e) {
            for c in children.take(256) {
                let _ = c.map(|c| image.find_child(&e, c.name()));
            }
        }
        let _ = resolve(image, n, e.path(), Last::Follow, Some(&reads));
    }
    let _: Vec<_> = reads.ranges(image).take(256).collect();
}

fuzz_target!(|data: &[u8]| {
    if let Ok(image) = Image::open(data) {
        exercise_image(&image);
        let _ = FileHeader::read(data, &image);
        if let Ok(view) = LayerView::open(data, &image) {
            let _ = view.verify();
            let _ = view.changes(&mut |_, _| {});
            let _ = view.stat(b"a");
            let mut buf = [0u8; 64];
            let _ = view.read_at(b"a", 0, &mut buf);
            let _ = view.read_link(b"a");
            let _ = view.list(b"", &mut |_, _| {});
        }
    }
    if let Ok(image) = Image::open_tables(data) {
        exercise_image(&image);
    }
    if let Ok(head) = extents::head_len(data)
        && let Some(slice) = data.get(..head)
        && let Ok(ext) = Extents::open(slice, data.len() as u64)
    {
        for e in ext.iter().take(256) {
            let _ = ext.find(e.name);
        }
    }
});
