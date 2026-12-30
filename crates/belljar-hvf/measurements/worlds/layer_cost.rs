//! Prints one ledgerbook run: what making a world's layer costs the process, as the
//! footprint just before carboy makes the empty layer in the world's memory and just after, and
//! what a spill of a write past the budget frees, from `spill_big` writing `MIB` MiB.
//!
//!     layer_cost [MIB]

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("layer_cost: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod measure {
    use std::sync::Mutex;

    use belljar::{Platform, World};
    use belljar_hvf::HvfPlatform;

    static SEEN: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

    fn probe(step: &'static str, bytes: u64) {
        SEEN.lock()
            .expect("world measurement requires a complete sample")
            .push((step, bytes));
    }

    fn at(seen: &[(&'static str, u64)], step: &str) -> u64 {
        seen.iter().find(|(s, _)| *s == step).map_or(0, |(_, b)| *b)
    }

    pub fn main() {
        let mib: u64 = std::env::args()
            .nth(1)
            .map_or(80, |v| v.parse().expect("MIB"));
        let dir = std::env::temp_dir().join(format!("belljar-layer-cost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch");
        let mut tree = belljar_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        let image = dir.join("tree.img");
        std::fs::write(&image, belljar_testkit::image::image_of(&tree, 1)).expect("image");
        let mut platform = HvfPlatform::new()
            .expect("the hypervisor")
            .with_footprint_probe(probe);
        let world = World::new(belljar_testkit::SPILL_BIG.to_vec())
            .args(vec![b"spill_big".to_vec(), mib.to_string().into_bytes()])
            .image(&image)
            .layer(dir.join("run.layer"));
        // A first world warms the framework and the page cache; the second is measured.
        platform.run(&world).expect("the first world");
        SEEN.lock()
            .expect("world measurement requires a complete sample")
            .clear();
        let out = platform.run(&world).expect("the measured world");
        let seen = SEEN
            .lock()
            .expect("world measurement requires a complete sample")
            .clone();
        let made = at(&seen, "layer-made").saturating_sub(at(&seen, "before-layer"));
        let freed = at(&seen, "before-spill").saturating_sub(at(&seen, "spilled"));
        let left = out.spilled_bytes.saturating_sub(freed);
        let _ = std::fs::remove_dir_all(&dir);
        let passed = out.status == 0 && (out.spills == 0 || left < 1 << 20);
        println!(
            "{{\"layer_made_bytes\":{made},\"spills\":{},\"spilled_bytes\":{},\"spill_freed_bytes\":{freed},\"spilled_left_bytes\":{left},\"elapsed_ticks\":{},\"passed\":{passed}}}",
            out.spills, out.spilled_bytes, out.elapsed_ticks
        );
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    measure::main();
}
