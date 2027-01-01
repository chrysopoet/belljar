//! Verifies the `RECOVERY_PROBE` guest microbenchmark on Apple silicon HVF:
//! 1. `pure`, `sentry`, and `vmexit` modes produce the exact same deterministic Sattolo
//!    pointer-chase checksum as a bare-metal host implementation.
//! 2. `sentry` traps (`getpid`) stay inside EL1 without increasing host VM exits over `pure`.
//! 3. `vmexit` traps (`getrandom`) trigger genuine host VM exits via `hvc #0` matching the
//!    expected trap count (`2000` burst + `1024 + 64 + 128` recovery traps).

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::sync::{Mutex, MutexGuard};

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-recovery-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    let path = dir.join("tree.img");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn host_expected_checksum() -> u64 {
    fn build(nodes: usize, stride_u64: usize, seed: u64) -> Vec<u64> {
        let mut perm: Vec<usize> = (0..nodes).collect();
        let mut st = seed;
        for i in (1..nodes).rev() {
            let j = (splitmix64(&mut st) % (i as u64)) as usize;
            perm.swap(i, j);
        }
        let mut buf = vec![0u64; nodes * stride_u64];
        for i in 0..nodes {
            let cur = perm[i];
            let nxt = perm[(i + 1) % nodes];
            buf[cur * stride_u64] = (nxt * stride_u64) as u64;
        }
        buf
    }

    fn chase(buf: &[u64], steps: usize, checksum: &mut u64) {
        let mut cur = 0usize;
        let mut acc = *checksum;
        for _ in 0..steps {
            cur = buf[cur] as usize;
            acc = (acc ^ (cur as u64)).wrapping_add(0x9E37_79B9_7F4A_7C15);
        }
        *checksum = acc;
    }

    let l1 = build(128, 16, 0x5EED_C0DE_1234_5678);
    let l2 = build(16384, 16, 0x5EED_C0DE_1234_5679);
    let dtlb = build(1024, 2048, 0x5EED_C0DE_1234_567A);

    let mut checksum = 0x1234_5678_9ABC_DEF0u64;
    for _ in 0..1024 {
        chase(&l1, 128, &mut checksum);
    }
    for _ in 0..64 {
        chase(&l2, 16384, &mut checksum);
    }
    for _ in 0..128 {
        chase(&dtlb, 1024, &mut checksum);
    }
    checksum
}

fn parse_u64_field(json: &str, key: &str) -> u64 {
    let needle = format!("\"{key}\":");
    let start = json
        .find(&needle)
        .unwrap_or_else(|| panic!("missing key {key} in {json}"))
        + needle.len();
    let rest = &json[start..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end]
        .parse::<u64>()
        .unwrap_or_else(|e| panic!("invalid u64 for {key} in {json}: {e}"))
}

#[test]
fn recovery_probe_separates_sentry_traps_from_vm_exits_with_exact_checksum_parity() {
    let _turn = turn();
    let img = image();
    let expected_checksum = host_expected_checksum();

    let mut platform = HvfPlatform::new().expect("hypervisor");

    let run_mode = |platform: &mut HvfPlatform, mode: &str| {
        let world = World::new(poet_vm_testkit::RECOVERY_PROBE.to_vec())
            .args(vec![b"recovery_probe".to_vec(), mode.as_bytes().to_vec()])
            .image(&img);
        let out = platform.run(&world).expect("recovery_probe runs");
        assert_eq!(
            out.status, 0,
            "mode {mode} failed with status {}",
            out.status
        );
        let text = std::str::from_utf8(&out.output).expect("utf-8 json");
        (out.exits, text.to_owned())
    };

    let (pure_exits, pure_json) = run_mode(&mut platform, "pure");
    let (sentry_exits, sentry_json) = run_mode(&mut platform, "sentry");
    let (vmexit_exits, vmexit_json) = run_mode(&mut platform, "vmexit");

    for (mode, json) in [
        ("pure", &pure_json),
        ("sentry", &sentry_json),
        ("vmexit", &vmexit_json),
    ] {
        assert_eq!(
            parse_u64_field(json, "checksum"),
            expected_checksum,
            "checksum mismatch in mode {mode}: {json}"
        );
        assert!(parse_u64_field(json, "frequency_hz") > 0);
        assert!(parse_u64_field(json, "l1_ticks") > 0);
        assert!(parse_u64_field(json, "l2_ticks") > 0);
        assert!(parse_u64_field(json, "dtlb_ticks") > 0);
    }

    assert_eq!(
        parse_u64_field(&pure_json, "trap_calls"),
        0,
        "pure mode must issue zero traps"
    );
    assert_eq!(
        sentry_exits, pure_exits,
        "EL1 sentry getpid traps must not incur additional host VM exits (sentry={sentry_exits}, pure={pure_exits})"
    );
    let expected_extra_exits = 1 + 2000 + 1024 + 64 + 128; // warm + burst + rounds
    assert!(
        vmexit_exits >= pure_exits + expected_extra_exits,
        "vmexit mode must incur host VM exits for getrandom (vmexit={vmexit_exits}, pure={pure_exits}, expected_extra>={expected_extra_exits})"
    );
    assert!(
        parse_u64_field(&vmexit_json, "trap_ticks") > parse_u64_field(&sentry_json, "trap_ticks"),
        "host VM exits should cost more ticks than EL1 sentry traps"
    );
}
