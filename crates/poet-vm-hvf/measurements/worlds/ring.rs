//! Measures the ring for the sentry's writes, on this machine, and prints one JSON
//! object for ledgerbook. `ring burst` runs 100,000 writes back to back; `ring sparse` runs 2,000
//! writes 20 us apart. Each run prints the guest's median time per write (in its own ticks, 24 MHz
//! here), the host thread's CPU time and its wall time, and what the host thread did.
//! A second argument of `direct` disables the ring for a matched exit control.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use std::time::Instant;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use poet_vm::{Platform, World};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use poet_vm_hvf::HvfPlatform;

/// Counter ticks in 20 us, at this machine's 24 MHz.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const TICKS_20_US: &str = "480";

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn image() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-ring-example-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = dir.join("tree.img");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("ring: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let (n, gap) = match mode.as_str() {
        "burst" => ("100000", "0"),
        "sparse" => ("2000", TICKS_20_US),
        other => {
            eprintln!("ring: unknown mode '{other}'; use burst or sparse");
            std::process::exit(2);
        }
    };
    // `no-remap` is the control: the ring's writes are not remapped, so the cost of the
    // remap is the difference between the two.
    let control = std::env::args().nth(2);
    let remap = control.as_deref() != Some("no-remap");
    let ring = control.as_deref() != Some("direct");
    let mut platform = HvfPlatform::new()
        .expect("the hypervisor")
        .with_ring(ring)
        .with_remap(remap);
    let world = World::new(poet_vm_testkit::WRITE_RING.to_vec())
        .args(vec![b"write_ring".to_vec(), n.into(), gap.into()])
        .image(image());
    let started = Instant::now();
    let out = platform.run(&world).expect("the world runs");
    let wall_ns = started.elapsed().as_nanos() as u64;
    let stats = platform.last_ring_stats();
    assert_eq!(stats.is_some(), ring);
    let stats = stats.unwrap_or_default();
    // The process's own footprint, read by the kernel, not sampled as the process tree is.
    let self_footprint = poet_vm_hvf::footprint::process_footprint();
    assert_eq!(out.status, 0, "the program ends cleanly");

    // The program's last line: "\nmedian_ticks=<median> n=<count>\n".
    let text = String::from_utf8_lossy(&out.output);
    let body = text.split_once("\nmedian_ticks=").expect("report").0;
    assert_eq!(body, "ABCDEFGH".repeat(n.parse().expect("write count")));
    let line = text
        .rsplit("median_ticks=")
        .next()
        .expect("the median line");
    let median_ticks: u64 = line
        .split_whitespace()
        .next()
        .expect("world measurement requires a complete sample")
        .parse()
        .expect("a number");
    let frequency = out.frequency_hz;
    let median_ns = median_ticks * 1_000_000_000 / frequency;
    println!(
        "{{\"mode\":\"{mode}\",\"ring\":{ring},\"exits\":{},\"remap\":{remap},\"calls\":{n},\"gap_ticks\":{gap},\"frequency_hz\":{frequency},\
\"median_ticks\":{median_ticks},\"median_ns\":{median_ns},\"served\":{},\"parks\":{},\
\"responder_cpu_ns\":{},\"wall_ns\":{wall_ns},\"responder_cpu_percent\":{:.4},\"self_footprint_bytes\":{self_footprint}}}",
        out.exits,
        stats.served,
        stats.parks,
        stats.cpu_ns,
        100.0 * stats.cpu_ns as f64 / wall_ns as f64,
    );
}
