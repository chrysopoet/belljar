//! What thread starts across worlds cost the process: runs `WORLDS` worlds on one
//! platform, each starting and joining `M` threads in turn (the testkit's `threads create M`),
//! and prints one JSON line: the growth of the process's footprint over them, and the host time.
//!
//!     thread_starts M WORLDS
//!
//! A first world runs before the measured ones, so the region and the image are made. Uses only
//! the public interface, so the same file measures an earlier build.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("thread_starts: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use poet_vm::{Platform, World};
    use poet_vm_hvf::footprint::process_footprint;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [m, worlds] = args.as_slice() else {
        eprintln!("usage: thread_starts M WORLDS");
        std::process::exit(2);
    };
    let worlds: u64 = worlds.parse().expect("WORLDS is a number");
    let dir = std::env::temp_dir().join(format!("poet-vm-thread-starts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let image = dir.join("tree.img");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    let world = World::new(poet_vm_testkit::THREADS.to_vec())
        .image(&image)
        .args(vec![
            b"threads".to_vec(),
            b"create".to_vec(),
            m.clone().into_bytes(),
        ]);
    let mut platform = poet_vm_hvf::HvfPlatform::new().expect("the hypervisor");
    assert_eq!(platform.run(&world).expect("the first world").status, 0);
    let before = process_footprint();
    let t = std::time::Instant::now();
    for _ in 0..worlds {
        let out = platform.run(&world).expect("the world runs");
        assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    }
    let ns = t.elapsed().as_nanos() as u64;
    let grown = process_footprint() as i64 - before as i64;
    let starts = worlds * m.parse::<u64>().expect("M is a number");
    println!(
        "{{\"grown_bytes\":{grown},\"starts\":{starts},\"host_ns\":{ns},\"ns_per_start\":{}}}",
        ns / starts.max(1)
    );
    let _ = std::fs::remove_dir_all(&dir);
}
