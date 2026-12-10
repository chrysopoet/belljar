//! Prints one ledgerbook run: the footprint a world adds by reading a 64 MiB image (ADR 0007's
//! criterion). `spec` runs it; a person may run it too: `cargo run --example footprint`.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "../tests/support/mod.rs"]
mod support;

/// The platform runs only on macOS on Apple silicon; elsewhere there is nothing to measure.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("footprint: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let dir = std::env::temp_dir().join(format!("belljar-footprint-ex-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    let m = belljar_hvf::footprint::measure_read(&image, belljar_testkit::READ_TREE)
        .unwrap_or_else(|e| panic!("measured read: {e}"));
    let _ = std::fs::remove_dir_all(&dir);
    let passed = m.status == 0 && m.added() < 1 << 20;
    // The result as JSON; the spec names each value with a pointer (measurements/belljar/step-4a).
    println!(
        "{{\"added_bytes\":{},\"before_bytes\":{},\"after_bytes\":{},\"image_bytes\":{},\"passed\":{}}}",
        m.added(),
        m.before,
        m.after,
        m.image_bytes,
        passed
    );
}
