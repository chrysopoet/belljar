//! The remap after a boundary call: a program writes 56 MiB of its own memory in one
//! call, so the host reads all of it. The host's read is charged to the process a second time;
//! the remap removes that charge, and the control, with the remap off, keeps it.
//! Run alone with `cargo test-remap`. The process footprint includes the output
//! buffer allocated between the probes. The regular suite checks those bytes
//! separately without making assertions about the kernel's accounting.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::Path;
use std::sync::Mutex;

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;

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
        .run(&World::new(poet_vm_testkit::WRITE_BIG.to_vec()).image(image))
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
#[ignore = "process footprint requires an isolated invocation: cargo test-remap"]
fn the_remap_removes_the_hosts_second_charge_and_the_control_keeps_it() {
    const MIB: u64 = 1 << 20;

    let dir = std::env::temp_dir().join(format!("poet-vm-remap-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    // The program's pages are pool pages the guest touched first, and the footprint
    // counts them when the host first reads them; the host's own read is a second charge on top.
    // The remap removes that second charge: its run ends one charge of the bytes read
    // below the control's, and the control keeps both.
    let control = run(&image, false);
    let charged = at(&control, "read") as i64 - at(&control, "before-read") as i64;
    let kept = at(&control, "remapped") as i64 - at(&control, "before-read") as i64;
    eprintln!("control: host read adds {charged} bytes; after the call {kept} bytes");
    assert!(
        charged >= 100 * MIB as i64,
        "the read counts the program's pages and the host's charge: {charged}"
    );
    assert!(
        (charged - kept).abs() < MIB as i64,
        "without the remap the charge stays: {kept}"
    );

    let remapped = run(&image, true);
    let read = at(&remapped, "read") as i64 - at(&remapped, "before-read") as i64;
    let after = at(&remapped, "remapped") as i64 - at(&remapped, "before-read") as i64;
    eprintln!("remap: host read adds {read} bytes; after the remap {after} bytes");
    assert!(
        read >= 100 * MIB as i64,
        "the host's read is charged before the remap: {read}"
    );
    assert!(
        read - after >= 54 * MIB as i64 && after <= 58 * MIB as i64,
        "the remap removes the host's charge of the 56 MiB read, and the program's pages stay: {after}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
