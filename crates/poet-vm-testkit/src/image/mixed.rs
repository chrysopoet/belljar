//! The mixed tree: a folder on disk with every shape a packed layout must hold.

use std::fs;
use std::io;
use std::path::Path;

/// Writes the mixed tree into `dir`, which must not exist, and returns the number of files and of
/// random bytes it holds: the same tree for the same code, every time.
///
/// It has sizes on each side of the inline, block and alignment limits, a folder of many blocks,
/// names that sort before `.`, symlinks short and long, odd modes, an empty folder, a FIFO and a
/// socket's node, random sizes, and a large file as the image's last bytes. Symlinks, nodes and
/// modes need a Unix file system.
#[cfg(unix)]
pub fn mixed_tree(dir: &Path) -> io::Result<(usize, usize)> {
    use std::os::unix::fs::{PermissionsExt, symlink};

    if dir.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists", dir.display()),
        ));
    }
    let mut rng = 0x9E37_79B9_7F4A_7C15u64;
    let mut bytes = |n: usize| -> Vec<u8> {
        (0..n)
            .map(|_| {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                rng as u8
            })
            .collect()
    };
    let file = |p: &Path, b: &[u8], mode: u32| -> io::Result<()> {
        fs::create_dir_all(p.parent().expect("a file has a folder"))?;
        fs::write(p, b)?;
        fs::set_permissions(p, fs::Permissions::from_mode(mode))
    };
    let mut files = 0usize;
    for n in [
        0usize, 1, 63, 64, 65, 4063, 4064, 4065, 4095, 4096, 4097, 8191, 8192, 12288, 16383, 16384,
        16385, 65536, 1_048_577, 3_145_733,
    ] {
        file(&dir.join(format!("sizes/{n}")), &bytes(n), 0o644)?;
        files += 1;
    }
    for i in 0..1500 {
        file(&dir.join(format!("many/f{i:04}")), &bytes(i % 300), 0o644)?;
        files += 1;
    }
    for name in [
        "!bang", "+plus", "-dash", ".hidden", "..dots", "a b", "Z", "~tilde",
    ] {
        file(&dir.join("sorting").join(name), name.as_bytes(), 0o644)?;
        files += 1;
    }
    file(&dir.join("sorting/\u{fc}ber"), b"utf-8", 0o644)?;
    files += 1;
    for (name, mode) in [
        ("ro", 0o444),
        ("own", 0o600),
        ("exec", 0o755),
        ("setuid", 0o4755),
    ] {
        file(&dir.join("modes").join(name), name.as_bytes(), mode)?;
        files += 1;
    }
    fs::create_dir_all(dir.join("modes/sticky"))?;
    fs::set_permissions(dir.join("modes/sticky"), fs::Permissions::from_mode(0o1777))?;
    fs::create_dir_all(dir.join("empty"))?;
    fs::create_dir_all(dir.join("links"))?;
    let link = |target: &str, name: &str| symlink(target, dir.join("links").join(name));
    link("../sizes/1", "relative")?;
    link("/etc/hostname", "absolute")?;
    link("missing", "dangling")?;
    link(&"d/".repeat(500), "long")?;
    fs::create_dir_all(dir.join("nodes"))?;
    super::make_node(&dir.join("nodes/pipe"), poet_vm_image::Kind::Fifo, 0o640)?;
    super::make_node(
        &dir.join("nodes/socket"),
        poet_vm_image::Kind::Socket,
        0o755,
    )?;
    let mut random = 0usize;
    for i in 0..400 {
        // Sizes spread over 1 B to 2 MiB, more of them small.
        let r = bytes(2);
        let exp = (r[0] % 22) as u32;
        let n = (1usize << exp) + (r[1] as usize) * (1 << exp) / 256;
        random += n;
        file(
            &dir.join(format!("random/d{:02}/f{i:03}", i % 20)),
            &bytes(n),
            0o644,
        )?;
        files += 1;
    }
    // The deepest entry is the image's last row, so its bytes end carboy's data.
    file(&dir.join("zz/zz/zz/zz-last"), &bytes(50_001), 0o644)?;
    files += 1;
    Ok((files, random))
}
