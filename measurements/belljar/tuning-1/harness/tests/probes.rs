//! Every probe runs once under the hypervisor, and its figures obey what the probe claims to measure. Needs
//! Hypervisor.framework, so it runs on the developer's Mac only (the local 5-minute group). The binary is copied
//! and signed ad hoc with the hypervisor entitlement, as the specs do.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::OnceLock;

fn binary() -> &'static PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("belljar-tuning-1-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("tuning-1");
        std::fs::copy(env!("CARGO_BIN_EXE_tuning-1"), &bin).unwrap();
        let entitlements = concat!(env!("CARGO_MANIFEST_DIR"), "/entitlements.plist");
        let signed = Command::new("codesign")
            .args(["-s", "-", "-f", "--entitlements", entitlements])
            .arg(&bin)
            .output()
            .unwrap();
        assert!(signed.status.success());
        bin
    })
}

fn output(args: &[&str]) -> Output {
    Command::new(binary()).args(args).output().unwrap()
}

/// The probe's JSON, after checking that it ended well.
fn probe(args: &[&str]) -> String {
    let out = output(args);
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn raw<'a>(json: &'a str, name: &str) -> &'a str {
    let key = format!("\"{name}\": ");
    let at = json
        .find(&key)
        .unwrap_or_else(|| panic!("{name} in {json}"))
        + key.len();
    let rest = &json[at..];
    &rest[..rest.find([',', '}']).unwrap()]
}

fn num(json: &str, name: &str) -> f64 {
    raw(json, name).parse().unwrap()
}

fn flag(json: &str, name: &str) -> bool {
    raw(json, name).parse().unwrap()
}

#[test]
fn a_world_that_exits_at_once_makes_one_exit() {
    assert_eq!(num(&probe(&["exit"]), "exits"), 1.0);
}

#[test]
fn a_kept_vm_is_cheaper_than_a_new_one() {
    let j = probe(&["reuse", "5"]);
    assert!(num(&j, "kept_vm_us") < num(&j, "fresh_vm_us"), "{j}");
}

#[test]
fn every_way_to_the_host_answers_and_the_guest_clock_agrees_with_the_host() {
    let n = 10_000.0;
    let j = probe(&["calls", "10000"]);
    assert_eq!(num(&j, "ring_wrong"), 0.0);
    assert_eq!(num(&j, "ring_answered"), n);
    // The three loops that exit, the two SMCCC-like calls through the hv_vcpu_get_reg path and one through the
    // null hvc, and exit_group. getpid and the ring never exit.
    assert_eq!(num(&j, "exits"), 3.0 * n + 4.0);
    assert_eq!(
        num(&j, "smccc_seen_by_host"),
        3.0,
        "Hypervisor.framework took an hvc for itself"
    );
    // The guest's ticks over its frequency, for its five loops, are most of what the host timed for the run.
    let ratio = num(&j, "guest_loops_us") / num(&j, "run_us");
    assert!(
        (0.8..=1.0).contains(&ratio),
        "guest {ratio} of the host's time: {j}"
    );
    for name in [
        "getpid_ns",
        "hvc_regs_ns",
        "hvc_mailbox_ns",
        "hvc_null_ns",
        "ring_ns",
    ] {
        assert!(num(&j, name) > 0.0, "{name}: {j}");
    }
}

#[test]
fn memory_the_vm_maps_is_freed_only_by_taking_it_out() {
    let kept = probe(&["touch", "anon", "16384", "16", "none"]);
    assert!(flag(&kept, "host_sees_writes"));
    assert!(num(&kept, "fp_touched_mib") > 15.0, "{kept}");
    assert!(num(&kept, "fp_freed_mib") > 15.0, "nothing freed: {kept}");
    let freed = probe(&["touch", "anon", "16384", "16", "unmap-reusable"]);
    assert!(flag(&freed, "host_sees_writes"));
    assert!(num(&freed, "fp_freed_mib") < 1.0, "{freed}");
    let replaced = probe(&["touch", "anon", "16384", "16", "replace"]);
    assert!(flag(&replaced, "host_sees_writes"));
    assert!(num(&replaced, "fp_freed_mib") < 1.0, "{replaced}");
    assert_eq!(
        num(&replaced, "nonzero_after_free"),
        0.0,
        "fresh pages read as zero"
    );
}

#[test]
fn an_image_mapped_from_its_file_is_read_whole_and_charged_nothing() {
    let file = probe(&["read", "file-private", "16"]);
    assert!(flag(&file, "sum_ok"));
    assert!(num(&file, "fp_read_mib") < 2.0, "{file}");
    let copy = probe(&["read", "anon-copy", "16"]);
    assert!(flag(&copy, "sum_ok"));
    assert!(num(&copy, "fp_read_mib") > 30.0, "charged twice: {copy}");
    assert!(
        num(&copy, "fp_remapped_mib") < 18.0,
        "once after the remap: {copy}"
    );
    let shared = output(&["read", "file-shared", "16"]);
    assert_eq!(
        shared.status.code(),
        Some(1),
        "hv_vm_map refuses a shared file mapping"
    );
}

#[test]
fn every_clone_keeps_its_source_and_sees_its_writes() {
    for kind in ["remap", "copy", "file-private"] {
        let j = probe(&["clone", kind, "16", "4"]);
        assert!(flag(&j, "clone_sees_writes"), "{kind}: {j}");
        assert!(flag(&j, "source_unchanged"), "{kind}: {j}");
    }
}

#[test]
fn an_unknown_probe_is_a_usage_error() {
    assert_eq!(output(&["nothing"]).status.code(), Some(2));
}

#[test]
fn the_host_baselines_read_the_image_and_free_their_memory() {
    let read = probe(&["read", "host", "16"]);
    assert!(flag(&read, "sum_ok"));
    assert!(num(&read, "fp_read_mib") < 2.0, "{read}");
    let kept = probe(&["touch", "host", "16384", "16", "none"]);
    assert!(num(&kept, "fp_freed_mib") > 15.0, "{kept}");
    let freed = probe(&["touch", "host", "16384", "16", "reusable"]);
    assert!(
        num(&freed, "fp_freed_mib") < 1.0,
        "madvise frees the host's own memory: {freed}"
    );
}

#[test]
fn the_floor_of_a_call_makes_no_exit_and_costs_more_than_the_loop() {
    let j = probe(&["floor", "100000"]);
    assert_eq!(num(&j, "exits"), 1.0, "only exit_group: {j}");
    assert!(num(&j, "loop_ns") < num(&j, "floor_ns"), "{j}");
    assert!(num(&j, "floor_ns") > 0.0, "{j}");
}

#[test]
fn the_ring_answers_every_call_whether_its_thread_spins_or_parks() {
    for (spin, answer) in [
        ("spin", "wake"),
        ("0", "wake"),
        ("0", "inline"),
        ("0", "lazy"),
        ("20", "lazy"),
    ] {
        let j = probe(&["ring", spin, "5", answer, "2000"]);
        assert_eq!(num(&j, "ring_wrong"), 0.0, "{spin} {answer}: {j}");
        assert_eq!(num(&j, "ring_answered"), 2000.0, "{spin} {answer}: {j}");
        if spin == "spin" {
            assert_eq!(num(&j, "parks"), 0.0, "{j}");
            assert_eq!(num(&j, "wakes"), 0.0, "a spinning thread needs no hvc: {j}");
        } else {
            assert!(
                num(&j, "wakes") > 0.0,
                "a parked thread is woken by hvc: {j}"
            );
        }
    }
}

#[test]
fn zeroed_pages_read_as_zero_after_a_free_that_keeps_their_contents() {
    let j = probe(&["touch", "anon", "16384", "16", "unmap-reusable", "zero"]);
    assert_eq!(num(&j, "nonzero_after_free"), 0.0, "{j}");
    assert!(flag(&j, "host_sees_writes"), "{j}");
    let kept = probe(&["touch", "anon", "16384", "16", "none", "zero"]);
    assert_eq!(num(&kept, "nonzero_after_free"), 0.0, "{kept}");
}

#[test]
fn the_host_touching_guest_pages_charges_them_twice_until_they_are_remapped() {
    for touch in ["host-read", "host-write", "host-pread"] {
        let j = probe(&["touch", "anon", "16384", "16", touch]);
        assert!(
            num(&j, "fp_freed_mib") > 30.0,
            "{touch}: charged twice: {j}"
        );
        let remapped = probe(&["touch", "anon", "16384", "16", &format!("{touch}-remap")]);
        assert!(
            num(&remapped, "fp_freed_mib") < 18.0,
            "{touch}: once after the remap: {remapped}"
        );
        assert!(flag(&remapped, "host_sees_writes"), "{remapped}");
    }
}

#[test]
fn the_files_of_an_image_read_whole_give_the_same_sum_every_way() {
    for mode in ["read", "map", "host-read", "host-map"] {
        let j = probe(&["files", mode]);
        assert!(flag(&j, "sum_ok"), "{mode}: {j}");
    }
}

#[test]
fn part_of_each_file_gives_the_same_sum_every_way() {
    for mode in ["read", "map", "host-read", "host-map"] {
        let j = probe(&["files", mode, "16"]);
        assert!(flag(&j, "sum_ok"), "{mode}: {j}");
        assert_eq!(num(&j, "part_bytes"), 16384.0, "{mode}: {j}");
    }
    // A part that is not whole 4 KiB pages, or larger than a file, is refused.
    assert_eq!(output(&["files", "map", "6"]).status.code(), Some(2));
    assert_eq!(output(&["files", "map", "2048"]).status.code(), Some(2));
}

#[test]
fn a_loop_that_frees_and_allocates_holds_its_reserve_and_reads_zero() {
    for (reserve, held) in [("0", 0.0), ("32", 32.0), ("64", 64.0)] {
        let j = probe(&["reserve", "64", reserve, "4"]);
        assert_eq!(num(&j, "nonzero"), 0.0, "reserve {reserve}: {j}");
        // The footprint between loops is the reserve, give or take the guest's own pages.
        let fp = num(&j, "fp_held_mib");
        assert!((fp - held).abs() < 2.0, "reserve {reserve}: {j}");
        assert!(num(&j, "fp_used_mib") >= 63.0, "reserve {reserve}: {j}");
    }
    // A reserve larger than the memory, or not whole 2 MiB blocks, is refused.
    assert_eq!(output(&["reserve", "64", "66", "4"]).status.code(), Some(2));
    assert_eq!(output(&["reserve", "64", "3", "4"]).status.code(), Some(2));
}

#[test]
fn a_pool_runs_every_world_through_its_processes() {
    let j = probe(&["pool", "2", "6"]);
    assert_eq!(num(&j, "processes"), 2.0, "{j}");
    assert!(num(&j, "world_us") > 0.0, "{j}");
    assert!(num(&j, "fp_idle_mib") > 0.0, "{j}");
    assert_eq!(output(&["pool", "0", "6"]).status.code(), Some(2));
}

#[test]
fn processes_mapping_one_image_are_not_charged_for_it_and_copies_are() {
    let shared = probe(&["share", "2", "64"]);
    assert!(flag(&shared, "sum_ok"), "{shared}");
    assert!(num(&shared, "fp_per_process_mib") < 4.0, "{shared}");
    // The control: a private copy of the image is charged to each process.
    let copied = probe(&["share", "2", "64", "anon-copy"]);
    assert!(flag(&copied, "sum_ok"), "{copied}");
    assert!(num(&copied, "fp_per_process_mib") >= 64.0, "{copied}");
    assert_eq!(
        output(&["share", "2", "64", "elsewhere"]).status.code(),
        Some(2)
    );
}
