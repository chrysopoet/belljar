//! The footprint of a read of a large image: mapping 64 MiB of it from its file and reading all of
//! it in a world adds under 1 MiB of footprint to the process (ADR 0007's criterion, from ADR 0004
//! decision 3). Its own file, because the footprint is the whole process's.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod support;

#[test]
fn reading_a_64_mib_image_adds_under_1_mib_of_footprint() {
    let dir = std::env::temp_dir().join(format!("belljar-footprint-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    let measured =
        belljar_hvf::footprint::measure_read(&image, belljar_testkit::READ_TREE, &[], None)
            .expect("measured read");
    eprintln!("{measured:?}");
    assert_eq!(measured.status, 0);
    assert!(
        measured.added() < 1 << 20,
        "a read of the image added {} bytes of footprint",
        measured.added()
    );
    let _ = std::fs::remove_dir_all(&dir);
}
