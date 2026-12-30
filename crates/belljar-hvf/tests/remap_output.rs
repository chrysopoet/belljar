//! The output of a large boundary write, independent of footprint accounting.
#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

mod support;

#[test]
fn the_large_boundary_write_keeps_every_byte_with_or_without_remapping() {
    let dir = std::env::temp_dir().join(format!("belljar-output-{}", std::process::id()));
    let image = support::write_64_mib_image(&dir);
    for remap in [false, true] {
        let mut platform = HvfPlatform::new().expect("a platform").with_remap(remap);
        let out = platform
            .run(&World::new(belljar_testkit::WRITE_BIG.to_vec()).image(&image))
            .expect("the world runs");
        assert_eq!(out.status, 0);
        assert_eq!(out.output.len(), 56 << 20);
        for page in out.output.as_chunks::<4096>().0 {
            assert_eq!(page[0], 1);
            assert!(page[1..].iter().all(|&b| b == 0));
        }
    }
    std::fs::remove_dir_all(dir).expect("remove the test image");
}
