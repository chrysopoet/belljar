//! Prints the output of the second of two worlds run in one process, on one platform, so the
//! image is kept mapped between them (ADR 0013): what a world costs after the first in a process
//! that keeps belljar. The program's output must be one JSON line (ADR 0026's `map_files`).
//!
//!     second_world IMAGE PROGRAM [ARGS...]

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("second_world: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [image, program, rest @ ..] = args.as_slice() else {
        eprintln!("usage: second_world IMAGE PROGRAM [ARGS...]");
        std::process::exit(2);
    };
    let elf = std::fs::read(program).expect("the program");
    let mut argv = vec![program.clone().into_bytes()];
    argv.extend(rest.iter().map(|a| a.clone().into_bytes()));
    let world = World::new(elf).args(argv).image(image);
    let mut platform = belljar_hvf::HvfPlatform::new().expect("the hypervisor");
    platform.run(&world).expect("the first world");
    let out = platform.run(&world).expect("the second world");
    print!("{}", String::from_utf8_lossy(&out.output));
    std::process::exit(out.status);
}
