//! Single-pass phases for the image-index Ledgerbook specification.
use poet_vm_image::{Image, Number};
use poet_vm_layer::ExtentFile;
use poet_vm_testkit::image::{FakeTree, image_of};
use std::collections::HashMap;
use std::time::Instant;

const FILES: usize = 2048;
const SIZE: usize = 16384;

fn main() {
    let groups = match std::env::args().nth(1).as_deref() {
        Some("unique") => FILES,
        Some("repeated") => 64,
        _ => panic!("choose unique or repeated"),
    };
    let mut tree = FakeTree::new();
    let mut paths = Vec::new();
    for i in 0..FILES {
        let path = format!("dir{:02}/file{:03}", i / 64, i % 64);
        let mut bytes = [1; SIZE];
        bytes[..8].copy_from_slice(&((i % groups) as u64).to_le_bytes());
        tree.file(path.as_bytes(), &bytes);
        paths.push(path);
    }
    let old = image_of(&tree, 1);
    let before = Image::open(&old).expect("initial fixture");
    let old_first = before
        .find(paths[0].as_bytes())
        .expect("lookup")
        .expect("original");
    tree.rewrite_unseen(paths[0].as_bytes(), &[42; SIZE]);
    let bytes = image_of(&tree, 1);
    let image = Image::open(&bytes).expect("edited fixture");
    image.verify().expect("valid fixture");
    assert_ne!(before.digest(), image.digest());
    let entries: Vec<_> = paths
        .iter()
        .map(|path| image.find(path.as_bytes()).expect("lookup").expect("file"))
        .collect();
    assert_ne!(entries[0].digest(), old_first.digest());
    let parents: Vec<_> = entries
        .iter()
        .map(|e| image.parent(e).expect("parent"))
        .collect();
    let start = Instant::now();
    let mut names = HashMap::with_capacity(FILES);
    for (entry, parent) in entries.iter().zip(&parents) {
        assert!(
            names
                .insert((parent.number(), entry.name()), entry.number())
                .is_none()
        );
    }
    let build_ns = start.elapsed().as_nanos();
    // An odd stride visits each row exactly once, across directory boundaries.
    let order: Vec<_> = (0..FILES).map(|i| (i * 131) % FILES).collect();
    let lookup = |indexed: bool| {
        let start = Instant::now();
        let found: Vec<_> = order
            .iter()
            .map(|&i| {
                if indexed {
                    return names[&(parents[i].number(), entries[i].name())];
                }
                image
                    .find_child(&parents[i], entries[i].name())
                    .expect("child lookup")
                    .expect("known file")
                    .number()
            })
            .collect();
        (found, start.elapsed().as_nanos())
    };
    let first = std::env::args().nth(2).expect("read order");
    let ((direct, direct_ns), (indexed, indexed_ns)) = if first == "direct" {
        (lookup(false), lookup(true))
    } else {
        let secondary = lookup(true);
        (lookup(false), secondary)
    };
    assert_eq!(direct, indexed);
    assert!(
        order
            .iter()
            .zip(&direct)
            .all(|(&i, &n)| entries[i].number() == n)
    );

    let start = Instant::now();
    let mut unique = HashMap::new();
    let mut owners: Vec<Number> = Vec::with_capacity(FILES);
    for entry in &entries {
        let owner = *unique.entry(entry.digest()).or_insert(entry.number());
        if owner != entry.number() {
            let source = image.entry(owner).expect("owner");
            assert_eq!(
                image.content(entry).expect("file"),
                image.content(&source).expect("source")
            );
        }
        owners.push(owner);
    }
    let reuse_ns = start.elapsed().as_nanos();
    assert_eq!(unique.len(), (groups + 1).min(FILES));
    let duplicate = (FILES - unique.len()) * SIZE;
    let mut out = vec![0; FILES * SIZE];
    let mut shared = vec![0; FILES * SIZE];
    let read = |indices: &[Number], buf: &mut [u8]| {
        let start = Instant::now();
        for (&number, slot) in indices.iter().zip(buf.as_chunks_mut::<SIZE>().0) {
            let entry = image.entry(number).expect("read row");
            assert_eq!(image.read_at(&entry, 0, slot).expect("file read"), SIZE);
        }
        start.elapsed().as_nanos()
    };
    let mut redirected: Vec<_> = order.iter().map(|&i| owners[i]).collect();
    if first == "stale" {
        redirected[0] = entries[64].number();
    }
    let (read_ns, shared_ns) = match first.as_str() {
        "direct" | "stale" => (read(&direct, &mut out), read(&redirected, &mut shared)),
        "shared" => {
            let shared_ns = read(&redirected, &mut shared);
            (read(&direct, &mut out), shared_ns)
        }
        _ => panic!("choose direct or shared first"),
    };
    assert!(out == shared, "redirected read differs after mutation");
    assert_eq!(&out[..SIZE], &[42; SIZE]);

    let path = std::env::temp_dir().join(format!("index-{}.ext", std::process::id()));
    assert!(!path.exists());
    let chunks = out.as_chunks::<SIZE>().0;
    let rows: Vec<_> = chunks
        .iter()
        .enumerate()
        .map(|(i, b)| (i as u64, b.as_slice()))
        .collect();
    ExtentFile::write(&path, &rows).expect("write fixture");
    let file = ExtentFile::open(&path).expect("checked extents");
    let extents: Vec<_> = file.extents().iter().collect();
    assert_eq!(extents.len(), FILES);
    let start = Instant::now();
    let contents: Vec<_> = extents
        .into_iter()
        .map(|extent| file.read(extent).expect("read extent"))
        .collect();
    let extent_ns = start.elapsed().as_nanos();
    assert!(
        contents
            .iter()
            .map(Vec::as_slice)
            .eq(chunks.iter().map(|b| b.as_slice()))
    );
    drop(file);
    std::fs::remove_file(path).expect("release fixture");
    println!(
        r#"{{"files":{FILES},"duplicate":{duplicate},"build":{build_ns},"direct":{direct_ns},"indexed":{indexed_ns},"reuse":{reuse_ns},"read":{read_ns},"shared":{shared_ns},"extent":{extent_ns}}}"#
    );
}
