//! Prints one ledgerbook run: the whole read of an image in a world, as `host_read` prints the
//! host's read of the same tree, so the two are compared on one observation (ADR zyq4).
//! `read_tree` walks the image once, listing each folder and reading each file by name, and the
//! time is the guest's counter from the program's start to its end.
//!
//!     world_read IMAGE

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("world_read: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use poet_vm::{Platform, World};

    let image = std::env::args().nth(1).expect("world_read IMAGE");
    let mut platform = poet_vm_hvf::HvfPlatform::new().expect("the hypervisor");
    let world = World::new(poet_vm_testkit::READ_TREE.to_vec())
        .image(&image)
        .args(vec![b"read_tree".to_vec(), b"1".to_vec()]);
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
    let ms = out.elapsed_ticks as f64 * 1e3 / out.frequency_hz.max(1) as f64;
    println!(
        "{{\"total_ms\":{ms:.3},\"ticks\":{},\"misses\":{}}}",
        out.elapsed_ticks, out.reads.misses
    );
}
