//! Both ways give the same files, bytes and checksum; every path is found; errors keep their identity.

use std::fs;
use std::path::{Path, PathBuf};

use carboy_spike_0::{Error, Host, Image, Sentry, compare_paths, pack, walk_and_read};

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("carboy-spike-0-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_tree(root: &Path) {
    // Names chosen so bytewise order and component order differ: `a-b` sorts between `a` and
    // `a/x` bytewise.
    for (path, body) in [
        ("a/x.txt", "x".repeat(64)),
        ("a/deep/y.txt", "y".repeat(200_000)),
        ("a-b/z.txt", String::new()),
        ("b.txt", "bee".into()),
        ("c/d/e/f.txt", "f".repeat(7)),
    ] {
        let p = root.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }
    fs::create_dir_all(root.join("empty")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("b.txt", root.join("link")).unwrap();
}

#[test]
fn both_ways_read_the_same_bytes() {
    let t = Tmp::new("same");
    let tree = t.0.join("tree");
    make_tree(&tree);
    let image = t.0.join("image");
    let packed = pack(&tree, &image).unwrap();

    let host = walk_and_read(&mut Host::new(&tree)).unwrap();
    let mut sentry = Sentry::new(Image::open(&image).unwrap(), true);
    let img = walk_and_read(&mut sentry).unwrap();

    assert_eq!(host.files, 5);
    assert_eq!(host.files, img.files);
    assert_eq!(host.dirs, img.dirs);
    assert_eq!(host.bytes, img.bytes);
    assert_eq!(host.bytes, 64 + 200_000 + 3 + 7);
    assert_eq!(host.checksum, packed.checksum);
    assert_eq!(img.checksum, packed.checksum);
    assert_eq!(host.calls, img.calls);
    assert_eq!(sentry.read_count(), Some(5));
}

#[test]
fn every_path_is_found_and_a_missing_one_is_not() {
    let t = Tmp::new("lookup");
    let tree = t.0.join("tree");
    make_tree(&tree);
    let image = t.0.join("image");
    pack(&tree, &image).unwrap();
    let img = Image::open(&image).unwrap();
    for i in 0..img.len() {
        assert_eq!(img.lookup(img.path(i)).unwrap(), i);
    }
    for i in 1..img.len() {
        assert_eq!(
            compare_paths(img.path(i - 1), img.path(i)),
            std::cmp::Ordering::Less
        );
    }
    assert!(matches!(img.lookup(b"a/nope.txt"), Err(Error::NotFound)));
    assert!(matches!(img.lookup(b"a-"), Err(Error::NotFound)));
}

#[test]
fn a_directory_is_not_opened_as_a_file() {
    let t = Tmp::new("kind");
    let tree = t.0.join("tree");
    make_tree(&tree);
    let image = t.0.join("image");
    pack(&tree, &image).unwrap();
    let mut s = Sentry::new(Image::open(&image).unwrap(), true);
    use carboy_spike_0::Files;
    assert!(matches!(s.open(b"a"), Err(Error::WrongKind)));
    assert!(matches!(s.open(b"missing"), Err(Error::NotFound)));
    assert!(matches!(s.close(42), Err(Error::BadFd)));
}

#[test]
fn a_damaged_image_is_refused() {
    let t = Tmp::new("bad");
    let tree = t.0.join("tree");
    make_tree(&tree);
    let image = t.0.join("image");
    pack(&tree, &image).unwrap();
    let mut bytes = fs::read(&image).unwrap();

    let short = t.0.join("short");
    fs::write(&short, &bytes[..bytes.len() - 1]).unwrap();
    assert!(matches!(Image::open(&short), Err(Error::BadImage(_))));

    bytes[0] = b'X';
    let magic = t.0.join("magic");
    fs::write(&magic, &bytes).unwrap();
    assert!(matches!(Image::open(&magic), Err(Error::BadImage(_))));
}
