//! Writes the images `measurements/worlds/base-start.toml` starts worlds over (ADR kpw8), into the folder
//! given:
//!
//!     base_images DIR
//!
//! `base.img` is a tree of 64 files of 1 MiB; `over.img` is that tree with one file changed and
//! one added, refreshed from `base.img`, so it keeps the 63 unchanged files in it; `whole.img` is
//! the changed tree whole, the image a world maps without a base.

fn main() {
    use belljar_image::build::{Previous, Refresh};

    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("base_images DIR"));
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut tree = belljar_testkit::image::FakeTree::new();
    for i in 0..64u8 {
        tree.file(format!("chunk{i:02}.bin").as_bytes(), &vec![i; 1 << 20]);
    }
    let base = belljar_testkit::image::image_of(&tree, 1);
    std::fs::write(dir.join("base.img"), &base).expect("base.img");
    tree.file(b"chunk00.bin", &vec![0xff; 1 << 20])
        .file(b"README.md", b"changed\n");
    std::fs::write(
        dir.join("whole.img"),
        belljar_testkit::image::image_of(&tree, 1),
    )
    .expect("whole.img");
    let previous = belljar_image::Image::open(&base).expect("the base opens");
    let sink = belljar_testkit::image::MemSink::new();
    let done = belljar_image::build::refresh_with(
        Previous {
            image: &previous,
            written: (i64::MAX / 2, 0),
        },
        &tree,
        &sink,
        1,
    )
    .expect("the refresh");
    assert!(matches!(done, Refresh::Made(ref m) if m.base.is_some()));
    std::fs::write(dir.join("over.img"), sink.into_bytes()).expect("over.img");
}
