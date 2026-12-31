//! A file mapping at an address the image's own mapping cannot show: the image's pages
//! named in level 3 tables, each copied at its first write. Runs on macOS on Apple silicon. One
//! VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_testkit::MAP_SHIFT;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// `/d/big.bin` as `map_shift.c` reads it: 12 MiB and 100 bytes, byte i being 'a' + i % 26.
const BIG_LEN: usize = (12 << 20) + 100;

fn big(i: usize) -> u8 {
    b'a' + (i % 26) as u8
}

/// The image of `/d/big.bin` and `/d/code.bin`, made once for the file's tests.
fn image() -> &'static PathBuf {
    static IMAGE: OnceLock<PathBuf> = OnceLock::new();
    IMAGE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("poet-vm-map-shift-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.folder(b"d");
        let bytes: Vec<u8> = (0..BIG_LEN).map(big).collect();
        tree.file(b"d/big.bin", &bytes);
        // `mov w0, #42; ret` at 0x2000 of 64 KiB, for `exec`.
        let mut code = vec![0u8; 64 << 10];
        code[0x2000..0x2008].copy_from_slice(&[0x40, 0x05, 0x80, 0x52, 0xc0, 0x03, 0x5f, 0xd6]);
        tree.file(b"d/code.bin", &code);
        let path = dir.join("big.img");
        std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
        path
    })
}

fn run_outcome(case: &str) -> poet_vm::Outcome {
    let _turn = turn();
    let world = World::new(MAP_SHIFT.to_vec())
        .image(image())
        .args(vec![b"map_shift".to_vec(), case.as_bytes().to_vec()]);
    let mut platform = HvfPlatform::new().expect("the platform");
    platform.run(&world).expect("the world runs")
}

fn run(case: &str) -> (i32, String) {
    let out = run_outcome(case);
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

/// The value of the count `name` in a counts build's run.
#[cfg(feature = "counts")]
fn count(counts: &poet_vm::Counts, name: &str) -> u64 {
    counts
        .counters
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no count {name}"))
        .value
}

/// A counts build reports every count of the table, in its order, and a file mapping at a shifted
/// address is named, not copied.
#[cfg(feature = "counts")]
#[test]
fn a_profile_build_reports_its_counts_in_the_table_order() {
    let out = run_outcome("shift");
    assert_eq!(out.status, 0);
    let counts = out.counts.expect("a counts build keeps its counts");
    let names: Vec<&str> = counts.counters.iter().map(|c| c.name).collect();
    let table: Vec<&str> = poet_vm_hvf::COUNT_NAMES.iter().map(|c| c.name).collect();
    assert_eq!(names, table);
    assert!(
        count(&counts, "image_named") > 0,
        "the shifted mapping is named"
    );
    assert!(count(&counts, "pool_peak_blocks") > 0);
    let total: u64 = counts
        .counters
        .iter()
        .filter(|c| c.name.starts_with("peak_") && c.unit == "blocks")
        .map(|c| c.value)
        .sum();
    assert_eq!(total, count(&counts, "pool_peak_blocks"));
}

/// Threads take the sentry's lock, and the counts show it.
#[cfg(feature = "counts")]
#[test]
fn threads_take_the_lock_and_the_counts_show_it() {
    let out = run_outcome("threads");
    assert_eq!(out.status, 0);
    let counts = out.counts.expect("a counts build keeps its counts");
    assert!(count(&counts, "locks") > 0);
    assert!(count(&counts, "lock_hold_ticks") > 0);
}

/// A build without the feature reports no counts, so a normal run's output has no `counts`.
#[cfg(not(feature = "counts"))]
#[test]
fn a_build_without_the_feature_reports_no_counts() {
    let out = run_outcome("shift");
    assert_eq!(out.status, 0);
    assert!(out.counts.is_none());
}

#[test]
fn a_mapping_at_a_shifted_address_shows_the_file_and_costs_no_copy() {
    assert_eq!(run("shift"), (0, "shift ok\n".to_string()));
}

#[test]
fn a_write_copies_one_page_and_leaves_the_image_as_it_was() {
    assert_eq!(run("write"), (0, "write ok\n".to_string()));
}

#[test]
fn pages_unmapped_or_mapped_over_read_zero() {
    assert_eq!(run("unmap"), (0, "unmap ok\n".to_string()));
}

#[test]
fn after_a_fork_each_side_sees_only_its_own_writes_to_the_files_pages() {
    assert_eq!(run("fork"), (0, "fork ok\n".to_string()));
}

#[test]
fn the_host_writes_a_file_page_and_the_images_own_range_to_standard_output() {
    let expect: String = (0x3000 + 0x2000..0x3000 + 0x2000 + 26)
        .chain(0x2000..0x2000 + 26)
        .map(|i| big(i) as char)
        .collect();
    assert_eq!(run("stdout"), (0, format!("{expect}\n")));
}

#[test]
fn threads_fault_on_the_same_slot_at_once() {
    assert_eq!(run("threads"), (0, "threads ok\n".to_string()));
}

#[test]
fn a_process_that_ends_gives_its_tables_and_blocks_back() {
    assert_eq!(run("reuse"), (0, "reuse ok\n".to_string()));
}

/// The image is mapped into the VM to be run as well as read: code mapped from a file runs at a
/// shifted address and at the image's own (before it, a fetch from the image faulted).
#[test]
fn code_mapped_from_a_file_runs_where_it_is_named_and_at_the_images_address() {
    assert_eq!(run("exec"), (0, "exec ok\n".to_string()));
}

/// A mapping that needs more level 3 tables than are free, while some are, takes a new
/// table block and is named; before, it fell back to a copy of the whole mapping.
#[test]
fn a_mapping_that_needs_more_tables_than_are_free_takes_a_new_table_block() {
    assert_eq!(run("tables"), (0, "tables ok\n".to_string()));
}

/// With the sentry's lock taken, a copy of a file mapped over a written range shows the
/// file: the range's zeroing, kept for after the lock, is done before the copy, not after it. The
/// copy is a shared writable mapping, in a world with a layer, and a write through it is in the
/// file after `munmap`.
#[test]
fn a_copy_mapped_over_written_memory_shows_the_file_with_threads() {
    let _turn = turn();
    let layer = image().with_extension(format!("copy-{}.layer", std::process::id()));
    let world = World::new(MAP_SHIFT.to_vec())
        .image(image())
        .layer(&layer)
        .args(vec![b"map_shift".to_vec(), b"copy".to_vec()]);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    let _ = std::fs::remove_file(&layer);
    assert_eq!(
        (
            out.status,
            String::from_utf8_lossy(&out.output).into_owned()
        ),
        (0, "copy ok\n".to_string())
    );
}
