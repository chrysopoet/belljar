//! Shared by the footprint test and the footprint example: a 64 MiB image of real bytes.

use std::path::{Path, PathBuf};

/// Writes a 64 MiB carboy image into `dir` and gives its path. The tree holds real bytes, so the
/// walk in the world reads them.
pub fn write_64_mib_image(dir: &Path) -> PathBuf {
    let mut tree = belljar_testkit::image::FakeTree::new();
    let chunk = vec![7u8; 1 << 20];
    for i in 0..64 {
        tree.file(format!("chunk{i:02}.bin").as_bytes(), &chunk);
    }
    std::fs::create_dir_all(dir).expect("scratch");
    let image = dir.join("big.img");
    std::fs::write(&image, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    assert!(
        std::fs::metadata(&image).expect("image").len() >= 64 << 20,
        "the image holds 64 MiB"
    );
    image
}
