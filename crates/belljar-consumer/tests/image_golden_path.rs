//! The golden path of the main README, as written there.

#[test]
fn the_golden_path_runs() -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::env::temp_dir().join(format!("carboy-golden-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("src"))?;
    std::fs::write(folder.join("src/main.rs"), "fn main() {}\n")?;
    let image_path = folder.with_extension("img");

    let made = belljar_layer::snapshot(&belljar_layer::walk::DirSource::new(&folder), &image_path)?;
    let mapped = belljar_layer::MappedImage::open(&image_path)?;
    let image = mapped.image();
    assert_eq!(image.digest(), made.digest);

    let main = image.find(b"src/main.rs")?.expect("packed");
    let mut buf = [0u8; 64];
    let n = image.read_at(&main, 0, &mut buf)?;
    assert_eq!(&buf[..n], b"fn main() {}\n");

    std::fs::remove_dir_all(&folder)?;
    std::fs::remove_file(&image_path)?;
    Ok(())
}
