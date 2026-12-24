//! Runs a program in a world, deterministic or not (ADR h5d2), and prints one JSON line with the
//! SHA-256 of its output, its status and the run's time, so a measurement can show that the same
//! deterministic world gives the same output digest every time.
//!
//!     deterministic --image IMAGE [--seed N] [--input TEXT] [--show] -- PROGRAM ARGS...
//!
//! Without `--seed` the world is not deterministic. `--show` writes the output to standard error. PROGRAM is a path on the host; its
//! interpreter, if it names one, is read from the image.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("deterministic: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};

    unsafe extern "C" {
        // The system's SHA-256 (CommonCrypto, in libSystem).
        fn CC_SHA256(data: *const u8, len: u32, md: *mut u8) -> *mut u8;
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| {
        args.iter()
            .take_while(|a| *a != "--")
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let program: Vec<String> = args
        .iter()
        .skip_while(|a| *a != "--")
        .skip(1)
        .cloned()
        .collect();
    let image = flag("--image").expect("--image IMAGE");
    let bytes = std::fs::read(program.first().expect("-- PROGRAM ARGS...")).expect("the program");
    let mut world = World::new(bytes)
        .image(&image)
        .args(program.iter().map(|a| a.as_bytes().to_vec()).collect())
        .input(flag("--input").unwrap_or_default().into_bytes());
    if let Some(seed) = flag("--seed") {
        world = world.deterministic(seed.parse().expect("--seed needs a number"));
    }
    let mut platform = belljar_hvf::HvfPlatform::new().expect("the hypervisor");
    let start = std::time::Instant::now();
    let out = platform.run(&world).expect("the world runs");
    let run_ms = start.elapsed().as_secs_f64() * 1e3;
    if args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--show")
    {
        eprint!("{}", String::from_utf8_lossy(&out.output));
    }
    let mut digest = [0u8; 32];
    // SAFETY: the output is a live slice of its length, and the digest has room for 32 bytes.
    unsafe {
        CC_SHA256(
            out.output.as_ptr(),
            out.output.len() as u32,
            digest.as_mut_ptr(),
        )
    };
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    println!(
        "{{\"output_sha256\":\"{hex}\",\"status\":{},\"output_bytes\":{},\"run_ms\":{run_ms:.3}}}",
        out.status,
        out.output.len()
    );
}
