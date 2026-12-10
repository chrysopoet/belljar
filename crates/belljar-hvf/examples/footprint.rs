//! Prints one ledgerbook run: the footprint a world adds by reading a 64 MiB image (ADR 0007's
//! criterion). `spec` runs it; a person may run it too: `cargo run --example footprint`.
//!
//!     footprint [--image PATH] [--layer]
//!
//! `--image` reads an image already written, so several processes can share one (ADR 0023's
//! eight worlds); without it the example writes its own. `--layer` has each world write a layer,
//! so the figure includes what making a layer costs.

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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut given = None;
    let mut with_layer = false;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--image" => given = Some(std::path::PathBuf::from(it.next().expect("--image PATH"))),
            "--layer" => with_layer = true,
            other => panic!("unknown argument {other}"),
        }
    }
    let dir = std::env::temp_dir().join(format!("belljar-footprint-ex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = given.unwrap_or_else(|| support::write_64_mib_image(&dir));
    let layer = with_layer.then(|| dir.join("run.layer"));
    let m =
        belljar_hvf::footprint::measure_read(&image, belljar_testkit::READ_TREE, layer.as_deref())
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
