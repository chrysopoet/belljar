//! Prints one ledgerbook run of the remap after a boundary call: a program writes 56 MiB
//! of its memory in one call, and the footprint is read before the host reads it, after the read,
//! and after the remap. `--no-remap` is the control. `spec` runs it; a person may run it too:
//! `cargo run --example remap`.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "../../tests/support/mod.rs"]
mod support;

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("remap: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
static SEEN: std::sync::Mutex<[u64; 3]> = std::sync::Mutex::new([0; 3]);

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn probe(step: &'static str, bytes: u64) {
    let slot = match step {
        "before-read" => 0,
        "read" => 1,
        _ => 2,
    };
    SEEN.lock()
        .expect("world measurement requires a complete sample")[slot] = bytes;
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};
    let remap = !std::env::args().any(|a| a == "--no-remap");
    let small = std::env::args().any(|a| a == "--small");
    let program = if small {
        belljar_testkit::WRITE_SMALL
    } else {
        belljar_testkit::WRITE_BIG
    };
    let dir = std::env::temp_dir().join(format!("belljar-remap-ex-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    let mut platform = belljar_hvf::HvfPlatform::new()
        .unwrap_or_else(|e| panic!("platform: {e}"))
        .with_remap(remap)
        .with_footprint_probe(probe);
    let out = platform
        .run(&World::new(program.to_vec()).image(&image))
        .unwrap_or_else(|e| panic!("world: {e}"));
    drop(platform);
    let _ = std::fs::remove_dir_all(&dir);
    let [before, read, remapped] = *SEEN
        .lock()
        .expect("world measurement requires a complete sample");
    let read_added = read as i64 - before as i64;
    let after_added = remapped as i64 - before as i64;
    let passed = out.status == 0 && out.output.len() == 56 << 20;
    // The result as JSON; the spec names each value with a pointer (measurements/belljar/step-4b1).
    println!(
        "{{\"remap\":{},\"read_added_bytes\":{},\"after_added_bytes\":{},\"before_bytes\":{},\"passed\":{}}}",
        remap, read_added, after_added, before, passed
    );
}
