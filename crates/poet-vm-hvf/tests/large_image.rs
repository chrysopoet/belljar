//! An image over 1 GiB: a world maps it whole, and a program reads a file that ends
//! past the first GiB, by mapping it and by reading it, with the same bytes the host made. Opt-in:
//! it writes an image of 1.25 GiB to the temporary folder, and removes it after.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use poet_vm::{Platform, World};
use poet_vm_hvf::HvfPlatform;
use poet_vm_image::Kind;
use poet_vm_image::build::{Source, SourceEntry, SourceError, SourceErrorKind, SourceFile};

/// The one file's length: 1.25 GiB, so its last bytes lie in the image's second GiB.
const BIG: u64 = (5 << 30) / 4;

/// The byte at `at` of the big file: a pattern that differs page by page.
fn byte(at: u64) -> u8 {
    ((at / 4096) % 251) as u8 ^ (at % 7) as u8
}

/// A tree of one folder `d` holding `big.bin`, made on demand so the test holds no copy of it.
struct Large;

struct Pattern {
    at: u64,
}

impl SourceFile for Pattern {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, SourceError> {
        let n = (buf.len() as u64).min(BIG - self.at) as usize;
        for (i, b) in buf[..n].iter_mut().enumerate() {
            *b = byte(self.at + i as u64);
        }
        self.at += n as u64;
        Ok(n)
    }
}

fn entry(name: &[u8], kind: Kind, size: u64) -> SourceEntry {
    SourceEntry {
        name: name.to_vec(),
        kind: Some(kind),
        mode: if kind == Kind::Folder { 0o755 } else { 0o644 },
        size,
        modified: (0, 0),
        changed: (0, 0),
        inode: 0,
    }
}

impl Source for Large {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        match path {
            b"" => Ok(vec![entry(b"d", Kind::Folder, 0)]),
            b"d" => Ok(vec![entry(b"big.bin", Kind::File, BIG)]),
            _ => Err(not_found()),
        }
    }

    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        match path {
            b"d/big.bin" => Ok(Box::new(Pattern { at: 0 })),
            _ => Err(not_found()),
        }
    }

    fn read_link(&self, _: &[u8]) -> Result<Vec<u8>, SourceError> {
        Err(not_found())
    }
}

fn not_found() -> SourceError {
    SourceError {
        kind: SourceErrorKind::NotFound,
        detail: String::new(),
    }
}

/// The sum `map_files` gives for the big file: each 8-byte word, little-endian, folded in.
fn expected_sum() -> u64 {
    let mut sum = 0u64;
    let mut at = 0;
    while at + 8 <= BIG {
        let word = u64::from_le_bytes(std::array::from_fn(|i| byte(at + i as u64)));
        sum = sum.wrapping_mul(1_000_003).wrapping_add(word);
        at += 8;
    }
    sum
}

fn field<'t>(text: &'t str, name: &str) -> &'t str {
    let key = format!("\"{name}\":");
    let at = text
        .find(&key)
        .unwrap_or_else(|| panic!("no {name} in {text}"))
        + key.len();
    let rest = &text[at..];
    let end = rest.find([',', '}']).expect("the value's end");
    &rest[..end]
}

#[test]
#[ignore = "writes a 1.25 GiB image; run with --ignored"]
fn a_file_past_the_first_gib_of_the_image_reads_whole() {
    let dir = std::env::temp_dir().join(format!("poet-vm-large-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch");
    let image = dir.join("large.img");
    poet_vm_layer::snapshot(&Large, &image).expect("the image");
    let len = std::fs::metadata(&image).expect("the image").len();
    assert!(len > 1 << 30, "the image is over 1 GiB: {len}");
    let want = expected_sum().to_string();
    let mut platform = HvfPlatform::new().expect("the hypervisor");
    for mode in ["map", "read"] {
        let world = World::new(poet_vm_testkit::MAP_FILES.to_vec())
            .args(vec![b"map_files".to_vec(), mode.as_bytes().to_vec()])
            .image(&image);
        let out = platform.run(&world).expect("the world runs");
        let text = String::from_utf8_lossy(&out.output).into_owned();
        assert_eq!(out.status, 0, "{mode}: {text}");
        assert_eq!(field(&text, "files"), "1", "{mode}: {text}");
        assert_eq!(field(&text, "bytes"), BIG.to_string(), "{mode}: {text}");
        assert_eq!(field(&text, "sum"), want, "{mode}: the host's bytes");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
