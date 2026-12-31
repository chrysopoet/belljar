//! Times a world's start on one kept platform: runs the smallest program
//! `--worlds` times and prints one JSON line with the median host time of a whole run.
//!
//!     start --worlds N [--image IMAGE [--base BASE] [--shared IMAGE]...] [--gap-ms MS] [--layer] [--touch-mib N]
//!
//! With `--touch-mib` each guest dirties that many MiB and checks for zeroes after remapping.
//!
//! Without `--image`, the image is one small file, written in a scratch folder. `--base` gives the
//! image its base (ADR kpw8); `measurements/worlds/base_images.rs` writes such a pair. `--shared`, repeated in
//! the image's order, gives it its shared images; `measurements/worlds/shared_images.rs` writes such a world. With `--layer`,
//! each world has a new layer, as a world that may write has: its making is in the time, and its
//! file is removed after the run, outside the timing.
//!
//! Each run is the platform's `run`: the file open, the image check, the load, the vCPU's run, and
//! the clear of the region that follows it. The program exits at once, so
//! the time is the cost of starting a world. `--gap-ms` waits between worlds, outside the timing,
//! so the clear has ended when the next world starts; without it, each start waits for the clear.
//! The output also carries the process's footprint after the last world (an idle world
//! costs nothing).

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("start: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use std::time::Instant;

    use poet_vm::{Platform, World};
    use poet_vm_hvf::HvfPlatform;

    let mut worlds = 101usize;
    let mut gap = std::time::Duration::ZERO;
    let mut image = None;
    let mut base = None;
    let mut shared = Vec::new();
    let mut layer = false;
    let mut touch = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--touch-mib" => {
                let mib = args.next().expect("--touch-mib needs a size");
                assert!(mib.parse::<u32>().is_ok_and(|n| n > 0));
                touch = Some(mib.into_bytes());
            }
            "--worlds" => {
                worlds = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| panic!("--worlds needs a number"))
            }
            "--image" => image = args.next().map(std::path::PathBuf::from),
            "--base" => base = args.next().map(std::path::PathBuf::from),
            "--shared" => shared.extend(args.next().map(std::path::PathBuf::from)),
            "--layer" => layer = true,
            "--gap-ms" => {
                gap = std::time::Duration::from_millis(
                    args.next()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or_else(|| panic!("--gap-ms needs a number")),
                )
            }
            other => panic!("unknown argument {other}"),
        }
    }
    let scratch = std::env::temp_dir().join(format!("poet-vm-start-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("scratch: {e}"));
    let image = image.unwrap_or_else(|| {
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        let path = scratch.join("tree.img");
        std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1))
            .unwrap_or_else(|e| panic!("image: {e}"));
        path
    });
    let layer_path = scratch.join("run.layer");
    let (program, expected) = if touch.is_some() {
        (poet_vm_testkit::TOUCH_BIG, 0)
    } else {
        (poet_vm_testkit::EXIT_STATUS, 42)
    };
    let mut platform = HvfPlatform::new().unwrap_or_else(|e| panic!("platform: {e}"));
    let mut times = Vec::with_capacity(worlds);
    let mut status_ok = true;
    for _ in 0..worlds {
        let mut world = World::new(program.to_vec());
        if let Some(size) = &touch {
            world = world.args(vec![b"touch_big".to_vec(), size.clone()]);
        }
        world.image = Some(image.clone());
        world.base = base.clone();
        world.shared = shared.clone();
        if layer {
            world = world.layer(&layer_path);
        }
        let t = Instant::now();
        let out = platform.run(&world).unwrap_or_else(|e| panic!("run: {e}"));
        times.push(t.elapsed().as_nanos() as u64);
        let _ = std::fs::remove_file(&layer_path);
        status_ok &= out.status == expected;
        if !gap.is_zero() {
            std::thread::sleep(gap);
        }
    }
    // Idle: the platform holds the image and the cleared region, and nothing runs.
    std::thread::sleep(std::time::Duration::from_millis(50));
    let idle_footprint = poet_vm_hvf::footprint::process_footprint();
    // The first world of a process pays for the VM's first vCPU use; it is reported apart.
    let _ = std::fs::remove_dir_all(&scratch);
    let first = times[0];
    let mut rest = times[1..].to_vec();
    rest.sort_unstable();
    let median = rest[rest.len() / 2];
    println!(
        "{{\"median_ns\":{},\"first_ns\":{},\"worlds\":{},\"min_ns\":{},\"max_ns\":{},\"gap_ms\":{},\"idle_footprint_bytes\":{},\"ran\":{}}}",
        median,
        first,
        worlds,
        rest[0],
        rest[rest.len() - 1],
        gap.as_millis(),
        idle_footprint,
        status_ok
    );
}
