//! A file mapping in a real world: `map_files` reads the same bytes by mapping each
//! file as by reading it, over large files whose pages are the image's and small ones that are
//! copies. One VM per process, so this file's test runs alone.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;

fn field<'t>(text: &'t str, name: &str) -> &'t str {
    let key = format!("\"{name}\":");
    let at = text
        .find(&key)
        .unwrap_or_else(|| panic!("no {name} in {text}"))
        + key.len();
    let rest = text[at..].trim_start_matches('"');
    let end = rest.find([',', '"', '}']).expect("the value's end");
    &rest[..end]
}

#[test]
fn mapping_and_reading_give_the_same_bytes() {
    let dir = std::env::temp_dir().join(format!("poet-vm-filemap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.folder(b"d");
    for (name, len) in [
        ("d/a.bin", 40_000usize),
        ("d/b.bin", 1 << 20),
        ("d/c.bin", 70_001),
    ] {
        let bytes: Vec<u8> = (0..len).map(|i| (i * 7 % 253) as u8).collect();
        tree.file(name.as_bytes(), &bytes);
    }
    tree.file(b"d/small.txt", b"a small file, copied");
    let image = dir.join("tree.img");
    std::fs::write(&image, poet_vm_testkit::image::image_of(&tree, 1)).expect("the image");
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    let mut seen = Vec::new();
    for mode in ["map", "read"] {
        let world = World::new(poet_vm_testkit::MAP_FILES.to_vec())
            .args(vec![b"map_files".to_vec(), mode.as_bytes().to_vec()])
            .image(&image);
        let out = platform.run(&world).expect("the world runs");
        let text = String::from_utf8_lossy(&out.output).into_owned();
        assert_eq!(out.status, 0, "{mode}: {text}");
        assert_eq!(field(&text, "files"), "4", "{text}");
        seen.push((
            field(&text, "bytes").to_string(),
            field(&text, "sum").to_string(),
        ));
    }
    assert_eq!(seen[0], seen[1], "the same bytes by mapping as by reading");
    for mode in ["map", "read"] {
        for schedule in ["serial", "parallel"] {
            let args = ["map_files", mode, schedule];
            let world = World::new(poet_vm_testkit::MAP_FILES.to_vec())
                .args(args.map(|s| s.as_bytes().to_vec()).to_vec())
                .image(&image);
            let out = platform.run(&world).expect("two readers");
            let text = String::from_utf8_lossy(&out.output);
            assert_eq!(out.status, 0, "{args:?}: {text}");
            assert_eq!(text.lines().count(), 2);
            for line in text.lines() {
                assert_eq!(field(line, "files"), "4");
                assert_eq!(field(line, "bytes"), seen[0].0);
                assert_eq!(field(line, "sum"), seen[0].1);
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
