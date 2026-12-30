//! The parts the probes' figures rest on, checked without a VM where one is not needed. macOS on Apple silicon
//! only, in the local 5-minute group.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::sync::Mutex;

use belljar_spike_1::{BASE, SENTRY_BASE, SIZE, TABLES, translate};
use belljar_tuning_1::hv::{Extra, REGION_B, REGION_C, footprint, map_anon, prepare, remap_copy};

const MIB: u64 = 1 << 20;

/// The footprint is the whole process's, so the tests that read it run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

unsafe extern "C" {
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
}

/// The kernel's own figure: `ri_phys_footprint` of `rusage_info_v2`, at byte 72.
fn rusage_footprint() -> u64 {
    let mut buf = [0u64; 64];
    // SAFETY: RUSAGE_INFO_V2 (2) writes a rusage_info_v2, smaller than the buffer.
    let r = unsafe { proc_pid_rusage(std::process::id() as i32, 2, buf.as_mut_ptr()) };
    assert_eq!(r, 0);
    buf[72 / 8]
}

fn touch(p: *mut u8, size: usize, step: usize, value: u8) {
    for i in (0..size).step_by(step) {
        // SAFETY: inside the mapping.
        unsafe { p.add(i).write_volatile(value) };
    }
}

#[test]
fn the_footprint_reader_agrees_with_the_kernel() {
    let _serial = SERIAL.lock().unwrap();
    let (a0, k0) = (footprint(), rusage_footprint());
    let p = map_anon(32 << 20);
    touch(p, 32 << 20, 16384, 1);
    let (a1, k1) = (footprint(), rusage_footprint());
    let grew = a1 - a0;
    assert!(grew.abs_diff(32 * MIB) < MIB, "task_info grew {grew}");
    assert!(
        (k1 - k0).abs_diff(grew) < MIB,
        "rusage grew {}, task_info {grew}",
        k1 - k0
    );
    assert!(a1.abs_diff(k1) < MIB, "task_info {a1}, rusage {k1}");
}

#[test]
fn the_extra_regions_are_mapped_where_they_should_be_and_nowhere_else() {
    let mem = map_anon(SIZE);
    let extras = [
        Extra {
            ipa: REGION_B,
            size: 64 << 20,
            read_only: false,
        },
        Extra {
            ipa: REGION_C,
            size: 4 << 20,
            read_only: true,
        },
    ];
    // SAFETY: `mem` is region A from `map_anon`, and there is no VM.
    unsafe { prepare(mem, &extras, 1, &[]) }.unwrap();
    // SAFETY: region A is SIZE bytes.
    let m = unsafe { std::slice::from_raw_parts(mem, SIZE) };
    for x in extras {
        let last = x.ipa + x.size as u64 - 1;
        assert_eq!(translate(m, x.ipa, true), Some(x.ipa));
        assert_eq!(translate(m, last, true), Some(last));
        assert_eq!(
            translate(m, last + 1, true),
            None,
            "nothing after {:#x}",
            x.ipa
        );
        // AP[2] (bit 7) makes a block read-only; both regions are never executable (PXN, UXN).
        let l2 = (TABLES + 0x1000 - BASE) as usize + ((x.ipa - BASE) >> 21) as usize * 8;
        let d = u64::from_le_bytes(m[l2..l2 + 8].try_into().unwrap());
        assert_eq!(d & (1 << 7) != 0, x.read_only);
        assert_eq!(d & (3 << 53), 3 << 53);
    }
    assert_eq!(
        translate(m, REGION_B - 1, true),
        Some(REGION_B - 1),
        "the program's block is still there"
    );
    assert_eq!(
        translate(m, SENTRY_BASE, true),
        None,
        "the sentry stays out of the program's reach"
    );
}

/// Tells whether the clone probe's small footprint comes from macOS or from the VM: the same copy and writes,
/// from the host only.
#[test]
fn a_remap_copy_written_by_the_host_is_charged_for_what_is_written() {
    let _serial = SERIAL.lock().unwrap();
    let size = 64 << 20;
    let src = map_anon(size);
    touch(src, size, 4096, 7);
    let f0 = footprint();
    let copy = remap_copy(src, size);
    assert!(footprint() - f0 < MIB, "the copy itself costs nothing");
    touch(copy, 16 << 20, 16384, 3);
    let grew = footprint() - f0;
    assert!(
        grew.abs_diff(16 * MIB) < 2 * MIB,
        "16 MiB written, charged {grew}"
    );
    // SAFETY: inside both mappings.
    unsafe {
        assert_eq!(*src, 7, "the source is unchanged");
        assert_eq!(*copy, 3);
        assert_eq!(
            *copy.add(16384 + 4096),
            7,
            "an unwritten 4 KiB page of the copy is the source's"
        );
    }
}
