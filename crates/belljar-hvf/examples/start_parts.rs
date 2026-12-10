//! Times the image check of a world's start, in release (ADR 0012, decision 1). Prints one JSON
//! line of the median nanoseconds of `MappedImage::open` over 100 runs.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("start_parts: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let image = std::path::PathBuf::from(std::env::args().nth(2).expect("--image IMAGE"));
    let mut check = Vec::new();
    for _ in 0..101 {
        let t = std::time::Instant::now();
        carboy_fs::MappedImage::open(&image).expect("image");
        check.push(t.elapsed().as_nanos() as u64);
    }
    check.remove(0);
    check.sort_unstable();
    println!("{{\"image_check_median_ns\":{}}}", check[check.len() / 2]);
}
