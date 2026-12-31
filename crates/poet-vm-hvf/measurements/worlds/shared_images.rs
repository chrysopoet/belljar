//! Writes the images `measurements/worlds/shared-start.toml` starts worlds over (ADR kpw8), into the folder
//! given:
//!
//!     shared_images DIR
//!
//! `root.img` is a root of 32 files of 1 MiB with the smallest program; `pack.img` a toolchain of
//! 256 files of 1 MiB; `world.img` places the pack at `/toolchains/pack` over the root and adds a
//! project file, keeping the root's and the pack's bytes in their images; `whole.img` is the same
//! tree with every byte copied in, the image a world maps without shared images.

fn main() {
    use poet_vm_image::place::{ImageSource, Placed};

    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("shared_images DIR"));
    std::fs::create_dir_all(&dir).expect("the folder");
    let mut root = poet_vm_testkit::image::FakeTree::new();
    for i in 0..32u8 {
        root.file(format!("lib/root{i:02}.bin").as_bytes(), &vec![i; 1 << 20]);
    }
    let mut pack = poet_vm_testkit::image::FakeTree::new();
    for i in 0..=255u8 {
        pack.file(format!("lib/pack{i:03}.bin").as_bytes(), &vec![i; 1 << 20]);
    }
    let mut project = poet_vm_testkit::image::FakeTree::new();
    project.file(b"main.c", b"int main(void) { return 0; }\n");
    let (root_bytes, pack_bytes) = (
        poet_vm_testkit::image::image_of(&root, 1),
        poet_vm_testkit::image::image_of(&pack, 1),
    );
    std::fs::write(dir.join("root.img"), &root_bytes).expect("root.img");
    std::fs::write(dir.join("pack.img"), &pack_bytes).expect("pack.img");
    let (root_image, pack_image) = (
        poet_vm_image::Image::open(&root_bytes).expect("the root opens"),
        poet_vm_image::Image::open(&pack_bytes).expect("the pack opens"),
    );
    let (root_source, pack_source) = (
        ImageSource::new(&root_image, 0),
        ImageSource::new(&pack_image, 1),
    );
    let placed = Placed::new(&root_source)
        .at(b"toolchains/pack", &pack_source)
        .expect("the pack placed")
        .at(b"workspace", &project)
        .expect("the project placed");
    let sink = poet_vm_testkit::image::MemSink::new();
    poet_vm_image::build::snapshot_shared(&placed, &[root_image, pack_image], &sink, 1)
        .expect("the world's image");
    std::fs::write(dir.join("world.img"), sink.into_bytes()).expect("world.img");
    let sink = poet_vm_testkit::image::MemSink::new();
    poet_vm_image::build::snapshot_with(&placed, &sink, 1).expect("the whole image");
    std::fs::write(dir.join("whole.img"), sink.into_bytes()).expect("whole.img");
}
