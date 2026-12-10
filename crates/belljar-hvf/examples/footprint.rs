//! Prints one ledgerbook run: the footprint a world adds by reading a 64 MiB image (ADR 0007's
//! criterion). `spec` runs it; a person may run it too: `cargo run --example footprint`.
//!
//!     footprint [--image PATH] [--layer] [--map-files map|read]
//!
//! `--image` reads an image already written, so several processes can share one (ADR 0023's
//! eight worlds); without it the example writes its own. `--layer` has each world write a layer,
//! so the figure includes what making a layer costs. `--map-files` runs `map_files` in place of
//! `read_tree`, mapping each file or reading it (ADR 0026); its criterion is under 2 MiB.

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
    let mut map_files: Option<String> = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--image" => given = Some(std::path::PathBuf::from(it.next().expect("--image PATH"))),
            "--layer" => with_layer = true,
            "--map-files" => map_files = Some(it.next().expect("--map-files map|read")),
            other => panic!("unknown argument {other}"),
        }
    }
    let dir = std::env::temp_dir().join(format!("belljar-footprint-ex-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = given.unwrap_or_else(|| support::write_64_mib_image(&dir));
    let layer = with_layer.then(|| dir.join("run.layer"));
    let (program, mode): (&[u8], Option<&[u8]>) = match map_files.as_deref() {
        Some(m) => (belljar_testkit::MAP_FILES, Some(m.as_bytes())),
        None => (belljar_testkit::READ_TREE, None),
    };
    let args: Vec<&[u8]> = mode.map(|m| vec![&b"map_files"[..], m]).unwrap_or_default();
    let m = belljar_hvf::footprint::measure_read(&image, program, &args, layer.as_deref())
        .unwrap_or_else(|e| panic!("measured read: {e}"));
    let limit = if map_files.is_some() {
        2 << 20
    } else {
        1 << 20
    };
    let _ = std::fs::remove_dir_all(&dir);
    let passed = m.status == 0 && m.added() < limit;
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
