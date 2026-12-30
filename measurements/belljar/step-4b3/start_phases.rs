//! Scratch: per-phase host time of a world's start (temporary timers in mac.rs).
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() { std::process::exit(1); }

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};
    use belljar_hvf::HvfPlatform;
    let image = std::path::PathBuf::from(std::env::args().nth(2).expect("--image IMAGE"));
    let worlds: usize = std::env::args().nth(4).and_then(|v| v.parse().ok()).unwrap_or(101);
    let program = belljar_testkit::EXIT_STATUS.to_vec();
    let mut platform = HvfPlatform::new().expect("platform");
    let mut rows: Vec<Vec<(&'static str, u64)>> = Vec::new();
    for _ in 0..worlds {
        let mut world = World::new(program.clone());
        world.image = Some(image.clone());
        belljar_hvf::PHASES.lock().expect("phases lock").clear();
        let out = platform.run(&world).expect("run");
        if rows.len() < 3 { eprintln!("exits={} status={} guest_ticks={} freq={}", out.exits, out.status, out.elapsed_ticks, out.frequency_hz); }
        rows.push(belljar_hvf::PHASES.lock().expect("phases lock").clone());
    }
    rows.remove(0);
    let names: Vec<&'static str> = rows[0].iter().map(|(n, _)| *n).collect();
    let mut out = String::from("{");
    for (i, name) in names.iter().enumerate() {
        let mut v: Vec<u64> = rows.iter().map(|r| r[i].1).collect();
        v.sort_unstable();
        if i > 0 { out.push(','); }
        out.push_str(&format!("\"{name}_ns\":{}", v[v.len() / 2]));
    }
    let crit: u64 = names.iter().enumerate().filter(|(_, n)| !matches!(**n, "zero_background" | "load_region" | "vcpu_regs" | "step_vcpu" | "read_result")).map(|(i, _)| { let mut v: Vec<u64> = rows.iter().map(|r| r[i].1).collect(); v.sort_unstable(); v[v.len()/2] }).sum();
    if !names.contains(&"zero_background") {
        out.push_str(",\"zero_background_ns\":0");
    }
    out.push_str(&format!(",\"critical_ns\":{crit}"));
    out.push('}');
    println!("{out}");
}
