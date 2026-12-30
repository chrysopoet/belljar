//! ADR 37g4: a layer that goes on from a kept one shares its file, sees what the kept layer's last
//! whole flush holds, and from then on is apart from it and from every other fork.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use belljar_image::Image;
use belljar_image::build::SourceErrorKind;
use belljar_image::layer::{Capacity, LayerError, LayerView};
use belljar_layer::walk::DirSource;
use belljar_layer::{FsError, LayerFile, LayerFileError, MappedImage, MappedLayer};
use belljar_testkit::image::FakeTree;

const CAP: Capacity = Capacity {
    entries: 256,
    path_bytes: 1 << 14,
    extents: 256,
    data_pages: 128,
};

fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "carboy-fork-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// An image of a small tree, at `dir/i.img`.
fn image_in(dir: &Path) -> MappedImage {
    let folder = dir.join("tree");
    let mut tree = FakeTree::new();
    tree.file(b"src/main.rs", b"fn main() {}\n")
        .file(b"big", &vec![9u8; 40_000]);
    tree.write_to(&folder).unwrap();
    belljar_layer::snapshot(&DirSource::new(&folder), &dir.join("i.img")).unwrap();
    MappedImage::open(&dir.join("i.img")).unwrap()
}

fn read<M: AsRef<[u8]> + AsMut<[u8]>>(
    layer: &mut LayerFile<'_, '_, M>,
    path: &[u8],
    len: usize,
) -> Result<Vec<u8>, LayerFileError> {
    let mut out = vec![0u8; len];
    let n = layer.apply(|l| l.read_at(path, 0, &mut out))?;
    out.truncate(n);
    Ok(out)
}

fn put<M: AsRef<[u8]> + AsMut<[u8]>>(layer: &mut LayerFile<'_, '_, M>, path: &[u8], bytes: &[u8]) {
    if matches!(
        layer.apply(|l| l.stat(path)),
        Err(LayerFileError::Layer(LayerError::NotFound))
    ) {
        layer.apply(|l| l.create_file(path, 0o644, 1)).unwrap();
    }
    layer.apply(|l| l.write(path, 0, bytes, 2)).unwrap();
}

fn missing<M: AsRef<[u8]> + AsMut<[u8]>>(layer: &mut LayerFile<'_, '_, M>, path: &[u8]) -> bool {
    matches!(
        layer.apply(|l| l.stat(path)),
        Err(LayerFileError::Layer(LayerError::NotFound))
    )
}

/// A kept layer with `a.txt` and `big` rewritten over several pages, flushed `flushes` times,
/// then given `after`, which no flush records.
fn kept_layer<'i, 'a>(path: &Path, image: &'i Image<'a>, flushes: u32) -> LayerFile<'i, 'a> {
    let mut kept = LayerFile::create(path, image, CAP, 2).unwrap();
    kept.apply(|l| l.write(b"big", 0, &[1u8; 50_000], 1))
        .unwrap();
    put(&mut kept, b"a.txt", b"kept");
    for _ in 0..flushes {
        kept.flush().unwrap();
    }
    put(&mut kept, b"after", b"not flushed");
    kept
}

#[test]
fn forks_of_a_kept_layer_see_its_last_flush_and_not_each_other() {
    let dir = scratch("apart");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let kept_path = dir.join("kept.layer");
    let mut kept = kept_layer(&kept_path, &image, 1);
    let kept_bytes = fs::read(&kept_path).unwrap();

    let (mut one, _) = LayerFile::fork(&kept_path, &dir.join("one.layer"), &image, 2).unwrap();
    let (mut two, _) = LayerFile::fork(&kept_path, &dir.join("two.layer"), &image, 2).unwrap();
    for fork in [&mut one, &mut two] {
        assert_eq!(read(fork, b"a.txt", 16).unwrap(), b"kept");
        assert_eq!(read(fork, b"big", 60_000).unwrap(), vec![1u8; 50_000]);
        assert!(
            read(fork, b"src/main.rs", 64)
                .unwrap()
                .starts_with(b"fn main")
        );
        // What the kept layer wrote after its flush is not in the fork.
        assert!(missing(fork, b"after"));
    }

    // Each writes over the kept files and adds its own, past its budget, so it spills.
    put(&mut one, b"a.txt", b"one!");
    put(&mut one, b"one.bin", &[3u8; 80_000]);
    put(&mut two, b"a.txt", b"two!");
    put(&mut two, b"two.bin", &[4u8; 80_000]);
    two.apply(|l| l.remove(b"src/main.rs")).unwrap();
    assert!(missing(&mut one, b"two.bin"));
    assert!(missing(&mut two, b"one.bin"));
    assert_eq!(read(&mut one, b"a.txt", 16).unwrap(), b"one!");
    assert!(!missing(&mut one, b"src/main.rs"));
    assert_eq!(one.flush().unwrap(), 2);
    assert_eq!(two.flush().unwrap(), 2);

    // The kept file is as it was, and the kept layer goes on and flushes apart from them.
    assert_eq!(fs::read(&kept_path).unwrap(), kept_bytes);
    assert_eq!(kept.flush().unwrap(), 2);
    let kept_now = fs::read(&kept_path).unwrap();
    let view = LayerView::open(&kept_now, &image).unwrap();
    view.verify().unwrap();
    assert_eq!(view.stat(b"one.bin"), Err(LayerError::NotFound));
    assert!(view.stat(b"after").is_ok());
    drop((one, two, kept));

    // Each fork's file reopens as that fork, read into a Vec or mapped.
    let mut again = LayerFile::open(&dir.join("one.layer"), &image, 2).unwrap();
    assert_eq!(read(&mut again, b"a.txt", 16).unwrap(), b"one!");
    assert_eq!(
        read(&mut again, b"one.bin", 90_000).unwrap(),
        vec![3u8; 80_000]
    );
    assert!(missing(&mut again, b"after"));
    let mut again = LayerFile::open_mapped(&dir.join("two.layer"), &image, 2).unwrap();
    assert_eq!(read(&mut again, b"a.txt", 16).unwrap(), b"two!");
    assert_eq!(
        read(&mut again, b"two.bin", 90_000).unwrap(),
        vec![4u8; 80_000]
    );
    assert!(missing(&mut again, b"src/main.rs"));
    assert!(missing(&mut again, b"one.bin"));
    drop(again);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_mapped_layer_reopens_from_either_slot_of_its_file() {
    let dir = scratch("slots");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let kept_path = dir.join("kept.layer");
    // Two flushes leave the tables in the slot at page 1, which the mapping covers.
    drop(kept_layer(&kept_path, &image, 2));
    let path = dir.join("fork.layer");
    let (mut fork, _) = LayerFile::fork(&kept_path, &path, &image, 2).unwrap();
    assert_eq!(read(&mut fork, b"a.txt", 16).unwrap(), b"kept");
    for (generation, name) in [(3, b"g3".as_slice()), (4, b"g4"), (5, b"g5")] {
        put(&mut fork, name, &vec![generation as u8; 20_000]);
        assert_eq!(fork.flush().unwrap(), generation);
        drop(fork);
        // Odd generations leave the tables in the slot past the data pages, which is copied.
        fork = LayerFile::open_mapped(&path, &image, 2).unwrap();
        for g in 3..=generation {
            let name = format!("g{g}");
            assert_eq!(
                read(&mut fork, name.as_bytes(), 30_000).unwrap(),
                vec![g as u8; 20_000]
            );
        }
        let vec_bytes = fs::read(&path).unwrap();
        LayerView::open(&vec_bytes, &image)
            .unwrap()
            .verify()
            .unwrap();
    }
    assert_eq!(read(&mut fork, b"big", 60_000).unwrap(), vec![1u8; 50_000]);
    drop(fork);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_fork_that_fails_leaves_no_file_and_says_why() {
    let dir = scratch("refused");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let kept_path = dir.join("kept.layer");
    drop(kept_layer(&kept_path, &image, 1));
    let path = dir.join("fork.layer");
    let left = |p: &Path| p.exists() || dir.join("fork.layer.fork").exists();
    let fork = |kept: &Path, image: &Image<'_>| {
        LayerFile::fork(kept, &path, image, 2).map(|(l, s)| {
            drop(l);
            s
        })
    };

    // A kept file over another image.
    let mut other_tree = FakeTree::new();
    other_tree.file(b"other", b"x");
    other_tree.write_to(&dir.join("other")).unwrap();
    belljar_layer::snapshot(&DirSource::new(dir.join("other")), &dir.join("o.img")).unwrap();
    let other = MappedImage::open(&dir.join("o.img")).unwrap();
    assert!(matches!(
        fork(&kept_path, &other.image()),
        Err(LayerFileError::Layer(LayerError::NotALayer))
    ));
    assert!(!left(&path));

    // A kept file that no flush wrote.
    let never = dir.join("never.layer");
    drop(LayerFile::create(&never, &image, CAP, 2).unwrap());
    assert!(matches!(
        fork(&never, &image),
        Err(LayerFileError::Layer(LayerError::NotALayer))
    ));
    assert!(!left(&path));

    // No kept file.
    assert!(matches!(
        fork(&dir.join("missing"), &image),
        Err(LayerFileError::Fs(FsError::Io {
            kind: SourceErrorKind::NotFound,
            ..
        }))
    ));
    assert!(!left(&path));

    // A kept file cut short: mapping it would fault, so it is refused.
    let short = dir.join("short.layer");
    let bytes = fs::read(&kept_path).unwrap();
    fs::write(&short, &bytes[..bytes.len() - 4096]).unwrap();
    assert!(matches!(
        fork(&short, &image),
        Err(LayerFileError::Layer(LayerError::Damaged))
    ));
    assert!(!left(&path));
    assert!(matches!(
        LayerFile::<MappedLayer>::open_mapped(&short, &image, 2),
        Err(LayerFileError::Layer(LayerError::Damaged))
    ));

    // A file already at the fork's path is replaced.
    fs::write(&path, b"in the way").unwrap();
    fork(&kept_path, &image).unwrap();
    assert!(!dir.join("fork.layer.fork").exists());
    let mut done = LayerFile::open_mapped(&path, &image, 2).unwrap();
    assert_eq!(read(&mut done, b"a.txt", 16).unwrap(), b"kept");
    drop(done);
    drop(other);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}

/// macOS's temporary folder is on APFS, which clones a file.
#[cfg(target_os = "macos")]
#[test]
fn a_fork_on_apfs_shares_the_kept_file() {
    let dir = scratch("apfs");
    let mapped = image_in(&dir);
    let image = mapped.image();
    let kept_path = dir.join("kept.layer");
    drop(kept_layer(&kept_path, &image, 1));
    let (fork, sharing) = LayerFile::fork(&kept_path, &dir.join("f.layer"), &image, 2).unwrap();
    assert_eq!(sharing, belljar_layer::Sharing::Shared);
    drop(fork);
    drop(mapped);
    fs::remove_dir_all(&dir).unwrap();
}
