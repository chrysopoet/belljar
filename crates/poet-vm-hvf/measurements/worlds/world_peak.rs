//! Prints one ledgerbook run: a world's own peak memory, as `Outcome::peak_memory` reports it,
//! beside the growth of the process's lifetime peak footprint across that world (ADR z6eg).
//! `spec` runs it (`measurements/worlds/world-peak.toml`); a person may run it too:
//!
//!     cargo run --release --example world_peak -- touch MIB | read
//!
//! `touch MIB` runs `touch_big`, which touches MIB MiB; `read` runs `read_tree` over a 64 MiB
//! image. The measured world is the platform's first, as a runner of one command runs it, so the
//! process's growth holds what the platform makes for a world as well as the world's memory.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[path = "../../tests/support/mod.rs"]
mod support;

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("world_peak: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use poet_vm::{Platform, World};

    #[repr(C)]
    struct RusageInfoV4 {
        uuid: [u8; 16],
        words: [u64; 36],
    }
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV4) -> i32;
    }
    /// `ri_phys_footprint` and `ri_lifetime_max_phys_footprint` of `rusage_info_v4`.
    fn footprints() -> (u64, u64) {
        let mut info = RusageInfoV4 {
            uuid: [0; 16],
            words: [0; 36],
        };
        // SAFETY: the kernel fills a `rusage_info_v4` of this process; the buffer is that large.
        let code = unsafe { proc_pid_rusage(std::process::id() as i32, 4, &mut info) };
        assert_eq!(code, 0, "proc_pid_rusage");
        // After the UUID: `ri_phys_footprint` is word 7, `ri_lifetime_max_phys_footprint` 28.
        (info.words[7], info.words[28])
    }

    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::env::temp_dir().join(format!("poet-vm-world-peak-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = support::write_64_mib_image(&dir);
    let world = match args.first().map(String::as_str) {
        Some("touch") => World::new(poet_vm_testkit::TOUCH_BIG.to_vec()).args(vec![
            b"touch_big".to_vec(),
            args.get(1).expect("touch MIB").as_bytes().to_vec(),
        ]),
        Some("read") => World::new(poet_vm_testkit::READ_TREE.to_vec()),
        _ => panic!("usage: world_peak touch MIB | read"),
    }
    .image(&image);
    let mut platform = poet_vm_hvf::HvfPlatform::new().expect("the platform");
    let (now, _) = footprints();
    let out = platform.run(&world).expect("the measured world");
    let (_, peak_after) = footprints();
    let process_growth = peak_after.saturating_sub(now);
    let _ = std::fs::remove_dir_all(&dir);
    // The world's figure bounds what it cost the process, from above, by less than four blocks.
    let excess = out.peak_memory as i64 - process_growth as i64;
    let passed = out.status == 0 && (0..8 << 20).contains(&excess);
    println!(
        "{{\"peak_memory_bytes\":{},\"process_growth_bytes\":{},\"excess_bytes\":{},\"footprint_before_bytes\":{},\"passed\":{}}}",
        out.peak_memory, process_growth, excess, now, passed
    );
}
