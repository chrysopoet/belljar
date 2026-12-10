//! The remap after a boundary call (ADR 0019): a program writes 56 MiB of its own memory in one
//! call, so the host reads all of it. The host's read is charged to the process a second time;
//! the remap removes that charge, and the control, with the remap off, keeps it. One test, since
//! one process holds one VM.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::Path;
use std::sync::Mutex;

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

mod support;

static SEEN: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

fn probe(step: &'static str, bytes: u64) {
    SEEN.lock().unwrap().push((step, bytes));
}

fn run(image: &Path, remap: bool) -> Vec<(&'static str, u64)> {
    SEEN.lock().unwrap().clear();
    let mut platform = HvfPlatform::new()
        .expect("a platform")
        .with_remap(remap)
        .with_footprint_probe(probe);
    let out = platform
        .run(&World::new(belljar_testkit::WRITE_BIG.to_vec()).image(image))
        .expect("the world runs");
    assert_eq!(out.status, 0);
    assert_eq!(
        out.output.len(),
        56 << 20,
        "the host read all of the program's memory"
    );
    drop(platform);
    SEEN.lock().unwrap().clone()
}

fn at(seen: &[(&'static str, u64)], step: &str) -> u64 {
    seen.iter()
        .find(|(s, _)| *s == step)
        .unwrap_or_else(|| panic!("no probe at {step}"))
        .1
}

#[test]
fn the_remap_removes_the_hosts_second_charge_and_the_control_keeps_it() {
    const MIB: u64 = 1 << 20;

    let dir = std::env::temp_dir().join(format!("belljar-remap-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    let control = run(&image, false);
    let charged = at(&control, "read") as i64 - at(&control, "before-read") as i64;
    let kept = at(&control, "remapped") as i64 - at(&control, "before-read") as i64;
    eprintln!("control: host read adds {charged} bytes; after the call {kept} bytes");
    assert!(
        charged >= 50 * MIB as i64,
        "the host's read is charged: {charged}"
    );
    assert!(
        kept >= 50 * MIB as i64,
        "without the remap the charge stays: {kept}"
    );

    let remapped = run(&image, true);
    let read = at(&remapped, "read") as i64 - at(&remapped, "before-read") as i64;
    let after = at(&remapped, "remapped") as i64 - at(&remapped, "before-read") as i64;
    eprintln!("remap: host read adds {read} bytes; after the remap {after} bytes");
    assert!(
        read >= 50 * MIB as i64,
        "the host's read is charged before the remap: {read}"
    );
    assert!(
        after.abs() < MIB as i64,
        "after the remap the footprint is within 1 MiB of what it was before the read: {after}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
