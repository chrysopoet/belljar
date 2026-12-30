//! The ways of answering a whole read (list every folder, read every file) from a mapped image.
//!
//! Every variant makes the file calls a guest would make and counts them; none allocates in its
//! loop. They differ in how a path is found and in how many calls a file takes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use carboy_spike_0::{Image, Kind, file_hash};
use memmap2::Mmap;

use crate::index::{self, FolderStates, Hash, Numbering, Numbers, Table};

/// How the open finds its file, and how many calls a file takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// No calls: hash every file by entry number. The cost of the harness itself.
    Floor,
    /// `open(path)` by binary search over the whole table, then two reads and a close.
    Path4,
    /// `open(path)` by a hash table of paths.
    Hash4,
    /// `openat(dir, name)`: binary search among the folder's own entries.
    Dirrel4,
    /// `open(entry number)`, the number the listing gave: no search.
    Byid4,
    /// One call that reads a whole file, found by binary search over the whole table.
    FusedPath1,
    /// One call that reads a whole file, found by the hash table.
    FusedHash1,
    /// One call that reads a whole file, found by `(dir, name)`.
    FusedDirrel1,
    /// One call that reads a whole file, by entry number.
    FusedById1,
    /// One call per folder returns its files' bytes with the listing.
    DirPlus,
    /// `hash4` with SipHash-1-3, keyed, in place of FNV-1a.
    Hash4Sip,
    /// `hash4` with FNV-1a, each slot holding a tag of the hash beside the row.
    Hash4FnvTag,
    /// `hash4` with SipHash-1-3 and a tag in each slot.
    Hash4SipTag,
    /// `hash4-sip-tag`, the hash continued from the folder's state with the name alone.
    Hash4SipResume,
    /// `hash4-sip-tag`, the table read from a file mapped beside the image (`IMAGE.sipidx`).
    Hash4Mapped,
    /// `byid4` through the table from entry number to row, numbers equal to rows.
    ById4Map,
    /// `byid4-map` with every other number unused.
    ById4MapGaps,
    /// `byid4-map` with the numbers a random permutation of the rows.
    ById4MapShuffled,
}

impl Variant {
    /// Parses the name given on the command line.
    pub fn parse(s: &str) -> Option<Variant> {
        use Variant::*;
        Some(match s {
            "floor" => Floor,
            "path4" => Path4,
            "hash4" => Hash4,
            "dirrel4" => Dirrel4,
            "byid4" => Byid4,
            "fused-path1" => FusedPath1,
            "fused-hash1" => FusedHash1,
            "fused-dirrel1" => FusedDirrel1,
            "fused-byid1" => FusedById1,
            "dirplus" => DirPlus,
            "hash4-sip" => Hash4Sip,
            "hash4-fnv-tag" => Hash4FnvTag,
            "hash4-sip-tag" => Hash4SipTag,
            "hash4-sip-resume" => Hash4SipResume,
            "hash4-mapped" => Hash4Mapped,
            "byid4-map" => ById4Map,
            "byid4-map-gaps" => ById4MapGaps,
            "byid4-map-shuffled" => ById4MapShuffled,
            _ => return None,
        })
    }
}

/// What a variant gave.
pub struct Report {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub calls: u64,
    pub checksum: u64,
    pub index_ms: f64,
    pub walk_ms: f64,
    pub total_ms: f64,
    /// The probe lengths of the variant's hash table, if it has one.
    pub probes: Option<index::Probes>,
}

const BUF: usize = 64 * 1024;

/// Per-folder lists of entries in index order, which is name order, and a hash table of paths.
struct Index {
    child_start: Vec<u32>,
    children: Vec<u32>,
    table: Vec<u32>,
    mask: usize,
    /// The table of a `hash4-*` variant other than `hash4`.
    other: Option<Table>,
    /// The folder states of `hash4-sip-resume`.
    states: Option<FolderStates>,
    /// The number tables of a `byid4-map*` variant.
    numbers: Option<Numbers>,
    /// The mapped table of `hash4-mapped`: its slots and mask.
    mapped: Option<(Mmap, usize)>,
}

impl Index {
    fn mapped_slots(&self) -> Option<(&[u64], usize)> {
        let (map, mask) = self.mapped.as_ref()?;
        // SAFETY: the file is the mask and then `mask + 1` little-endian u64 slots, 8-aligned in
        // a page-aligned mapping; this program wrote it on this machine, which is little-endian.
        let slots =
            unsafe { std::slice::from_raw_parts(map[8..].as_ptr() as *const u64, mask + 1) };
        Some((slots, *mask))
    }
}

use index::fnv;

fn build_index(img: &Image) -> Index {
    let n = img.len();
    let mut child_start = vec![0u32; n + 2];
    let mut parent = vec![u32::MAX; n];
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut counts = vec![0u32; n + 1];
    for (i, slot) in parent.iter_mut().enumerate() {
        while stack.last().is_some_and(|&(_, end)| i >= end) {
            stack.pop();
        }
        let p = stack.last().map_or(n, |&(d, _)| d);
        *slot = p as u32;
        counts[p] += 1;
        if img.entry(i).kind == Kind::Dir {
            stack.push((i, img.entry(i).size as usize));
        }
    }
    for p in 0..=n {
        child_start[p + 1] = child_start[p] + counts[p];
    }
    let mut fill = child_start.clone();
    let mut children = vec![0u32; n];
    for (i, &p) in parent.iter().enumerate() {
        let p = p as usize;
        children[fill[p] as usize] = i as u32;
        fill[p] += 1;
    }
    let size = (2 * n).next_power_of_two().max(2);
    let mut table = vec![u32::MAX; size];
    let mask = size - 1;
    for i in 0..n {
        let mut at = fnv(img.path(i)) as usize & mask;
        while table[at] != u32::MAX {
            at = (at + 1) & mask;
        }
        table[at] = i as u32;
    }
    Index {
        child_start,
        children,
        table,
        mask,
        other: None,
        states: None,
        numbers: None,
        mapped: None,
    }
}

/// The index a variant needs: the first sitting's, and the table, states or numbers of the
/// variant. `image` names the image file, beside which `hash4-mapped` finds its table.
fn build_for(
    img: &Image,
    variant: Variant,
    image: Option<&std::path::Path>,
) -> Result<Index, String> {
    let mut idx = build_index(img);
    match variant {
        Variant::Hash4Sip => idx.other = Some(Table::build(img, Hash::Sip, false)),
        Variant::Hash4FnvTag => idx.other = Some(Table::build(img, Hash::Fnv, true)),
        Variant::Hash4SipTag => idx.other = Some(Table::build(img, Hash::Sip, true)),
        Variant::Hash4SipResume => {
            idx.other = Some(Table::build(img, Hash::Sip, true));
            idx.states = Some(FolderStates::build(img));
        }
        Variant::Hash4Mapped => {
            let image = image.ok_or("hash4-mapped needs the image's file")?;
            let p = index_file(image);
            let f = std::fs::File::open(&p)
                .map_err(|e| format!("{}: {e}; make it with `spike-0b index`", p.display()))?;
            // SAFETY: the file is not changed while it is mapped; this program made it.
            let map = unsafe { Mmap::map(&f) }.map_err(|e| e.to_string())?;
            let mask = u64::from_le_bytes(map[..8].try_into().expect("8 bytes")) as usize;
            if map.len() != 8 + (mask + 1) * 8 {
                return Err("the index file has the wrong length".into());
            }
            idx.mapped = Some((map, mask));
        }
        Variant::ById4Map => idx.numbers = Some(Numbers::build(img.len(), Numbering::Ordered)),
        Variant::ById4MapGaps => idx.numbers = Some(Numbers::build(img.len(), Numbering::Gaps)),
        Variant::ById4MapShuffled => {
            idx.numbers = Some(Numbers::build(img.len(), Numbering::Shuffled))
        }
        _ => {}
    }
    Ok(idx)
}

/// The file of the stored table of `hash4-mapped`, beside the image.
pub fn index_file(image: &std::path::Path) -> std::path::PathBuf {
    let mut p = image.as_os_str().to_owned();
    p.push(".sipidx");
    p.into()
}

/// Writes the tagged SipHash table of `img` beside its file, for `hash4-mapped`.
pub fn write_index(img: &Image, image: &std::path::Path) -> Result<usize, String> {
    let t = Table::build(img, Hash::Sip, true);
    let bytes = t.to_bytes().expect("tagged");
    let p = index_file(image);
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    Ok(bytes.len())
}

impl Index {
    /// The entries directly inside `dir` (`None` is the root), in name order.
    fn list(&self, img: &Image, dir: Option<usize>) -> &[u32] {
        let p = dir.unwrap_or(img.len());
        &self.children[self.child_start[p] as usize..self.child_start[p + 1] as usize]
    }

    fn by_hash(&self, img: &Image, path: &[u8]) -> Option<usize> {
        let mut at = fnv(path) as usize & self.mask;
        loop {
            let e = self.table[at];
            if e == u32::MAX {
                return None;
            }
            if img.path(e as usize) == path {
                return Some(e as usize);
            }
            at = (at + 1) & self.mask;
        }
    }

    fn by_name(&self, img: &Image, dir: Option<usize>, name: &[u8]) -> Option<usize> {
        let kids = self.list(img, dir);
        kids.binary_search_by(|&k| img.name(k as usize).cmp(name))
            .ok()
            .map(|at| kids[at] as usize)
    }
}

struct Fds<'a> {
    open: Vec<Option<(u32, u32)>>,
    free: Vec<usize>,
    read_set: &'a [AtomicU64],
}

fn set_bit(set: &[AtomicU64], entry: usize) {
    set[entry / 64].fetch_or(1 << (entry % 64), Ordering::Relaxed);
}

impl Fds<'_> {
    fn open(&mut self, entry: usize, bit: usize) -> usize {
        set_bit(self.read_set, bit);
        let o = Some((entry as u32, 0));
        match self.free.pop() {
            Some(fd) => {
                self.open[fd] = o;
                fd
            }
            None => {
                self.open.push(o);
                self.open.len() - 1
            }
        }
    }

    fn read(&mut self, img: &Image, fd: usize, buf: &mut [u8]) -> usize {
        let (e, pos) = self.open[fd].as_mut().expect("open fd");
        let data = img.data(*e as usize);
        let n = (data.len() - *pos as usize).min(buf.len());
        buf[..n].copy_from_slice(&data[*pos as usize..*pos as usize + n]);
        *pos += n as u32;
        n
    }

    fn close(&mut self, fd: usize) {
        self.open[fd] = None;
        self.free.push(fd);
    }
}

/// Reads `img` completely with `variant`. Returns the report, or an error text.
#[cfg(test)]
pub fn run(img: &Image, variant: Variant, threads: usize) -> Result<Report, String> {
    run_at(img, None, variant, threads)
}

/// [`run`], with the image's file for a variant that maps a table beside it.
pub fn run_at(
    img: &Image,
    image: Option<&std::path::Path>,
    variant: Variant,
    threads: usize,
) -> Result<Report, String> {
    let t = Instant::now();
    let idx = build_for(img, variant, image)?;
    let index_ms = t.elapsed().as_secs_f64() * 1e3;
    let bits = idx.numbers.as_ref().map_or(img.len(), Numbers::highest);
    let read_set: Vec<AtomicU64> = (0..bits / 64 + 1).map(|_| AtomicU64::new(0)).collect();
    let mut buf = vec![0u8; BUF];
    let mut acc = Vec::new();
    let (mut calls, mut dirs, mut bytes, mut checksum) = (0u64, 0u64, 0u64, 0u64);
    let mut files: Vec<(u32, u32)> = Vec::new(); // (dir entry + 1, entry), 0 for the root

    let start = Instant::now();
    if variant == Variant::Floor {
        for i in 0..img.len() {
            if img.entry(i).kind == Kind::File {
                copy_out(img, i, &mut buf, &mut acc);
                checksum = checksum.wrapping_add(file_hash(img.path(i), &acc));
                bytes += acc.len() as u64;
            } else if img.entry(i).kind == Kind::Dir {
                dirs += 1;
            }
        }
        let total_ms = start.elapsed().as_secs_f64() * 1e3;
        return Ok(Report {
            files: img.len() as u64 - dirs,
            dirs: dirs + 1,
            bytes,
            calls: 0,
            checksum,
            index_ms,
            walk_ms: 0.0,
            total_ms,
            probes: None,
        });
    }

    let mut stack: Vec<Option<usize>> = vec![None];
    while let Some(dir) = stack.pop() {
        // A folder is opened, listed with two getdents calls, and closed: four calls.
        calls += if variant == Variant::DirPlus { 3 } else { 4 };
        dirs += 1;
        let kids = idx.list(img, dir);
        for &k in kids {
            let k = k as usize;
            match img.entry(k).kind {
                Kind::Dir => stack.push(Some(k)),
                Kind::File => {
                    if variant == Variant::DirPlus {
                        copy_out(img, k, &mut buf, &mut acc);
                        set_bit(&read_set, k);
                        checksum = checksum.wrapping_add(file_hash(img.path(k), &acc));
                        bytes += acc.len() as u64;
                        files.push((0, 0));
                    } else {
                        let k = idx.numbers.as_ref().map_or(k as u32, |n| n.row_to_num[k]);
                        files.push((dir.map_or(0, |d| d as u32 + 1), k));
                    }
                }
                Kind::Symlink => {}
            }
        }
    }
    let walk_ms = if variant == Variant::DirPlus {
        0.0
    } else {
        start.elapsed().as_secs_f64() * 1e3
    };

    if variant != Variant::DirPlus {
        let chunk = files.len().div_ceil(threads.max(1)).max(1);
        let parts: Vec<Result<(u64, u64, u64), String>> = if threads <= 1 {
            vec![read_files(img, &idx, variant, &files, &read_set)]
        } else {
            std::thread::scope(|s| {
                let hs: Vec<_> = files
                    .chunks(chunk)
                    .map(|c| s.spawn(|| read_files(img, &idx, variant, c, &read_set)))
                    .collect();
                hs.into_iter()
                    .map(|h| h.join().expect("reader thread"))
                    .collect()
            })
        };
        for p in parts {
            let (c, b, h) = p?;
            calls += c;
            bytes += b;
            checksum = checksum.wrapping_add(h);
        }
    }
    let total_ms = start.elapsed().as_secs_f64() * 1e3;
    let nfiles = files.len() as u64;
    if variant != Variant::DirPlus {
        let set: u64 = read_set
            .iter()
            .map(|w| w.load(Ordering::Relaxed).count_ones() as u64)
            .sum();
        if set != nfiles {
            return Err("the read set does not hold every file".into());
        }
    }
    // SPIKE0B_NO_PROBES leaves the probe count out, so the footprint shows the table alone: the
    // count allocates a vector as long as the table (carboy ADR 0004, open question on the footprint).
    let count_probes = std::env::var_os("SPIKE0B_NO_PROBES").is_none();
    let probes = match (&idx.other, variant) {
        _ if !count_probes => None,
        (Some(t), _) => Some(t.probes(img)),
        (None, Variant::Hash4 | Variant::FusedHash1) => {
            Some(Table::build(img, Hash::Fnv, false).probes(img))
        }
        _ => None,
    };
    Ok(Report {
        files: nfiles,
        dirs,
        bytes,
        calls,
        checksum,
        index_ms,
        walk_ms,
        total_ms,
        probes,
    })
}

/// Copies the data of entry `e` into `acc` through a 64 KiB buffer, as a program's reads would.
/// Returns the number of chunks, at least one.
fn copy_out(img: &Image, e: usize, buf: &mut [u8], acc: &mut Vec<u8>) -> u64 {
    let data = img.data(e);
    acc.clear();
    let mut pos = 0;
    let mut chunks = 0;
    loop {
        let n = (data.len() - pos).min(BUF);
        buf[..n].copy_from_slice(&data[pos..pos + n]);
        acc.extend_from_slice(&buf[..n]);
        pos += n;
        chunks += 1;
        if pos >= data.len() {
            return chunks;
        }
    }
}

/// Reads the files of one slice with the variant's calls: returns calls, bytes and checksum.
fn read_files(
    img: &Image,
    idx: &Index,
    variant: Variant,
    files: &[(u32, u32)],
    read_set: &[AtomicU64],
) -> Result<(u64, u64, u64), String> {
    let mut fds = Fds {
        open: Vec::new(),
        free: Vec::new(),
        read_set,
    };
    let (mut buf, mut acc) = (vec![0u8; BUF], Vec::new());
    let (mut calls, mut bytes, mut checksum) = (0u64, 0u64, 0u64);
    for &(d, k) in files {
        // `k` is the listing's handle: the row, or for `byid4-map*` the entry number.
        let (k, bit) = match &idx.numbers {
            Some(n) => (n.num_to_row[k as usize] as usize, k as usize),
            None => (k as usize, k as usize),
        };
        let dir = if d == 0 { None } else { Some(d as usize - 1) };
        let path = img.path(k);
        let found = match variant {
            Variant::Path4 | Variant::FusedPath1 => img.lookup(path).ok(),
            Variant::Hash4 | Variant::FusedHash1 => idx.by_hash(img, path),
            Variant::Dirrel4 | Variant::FusedDirrel1 => idx.by_name(img, dir, img.name(k)),
            Variant::Hash4Sip | Variant::Hash4FnvTag | Variant::Hash4SipTag => {
                idx.other.as_ref().expect("table").find(img, path)
            }
            Variant::Hash4SipResume => {
                let h = idx
                    .states
                    .as_ref()
                    .expect("states")
                    .hash_in(img, dir, img.name(k));
                idx.other.as_ref().expect("table").find_hashed(img, path, h)
            }
            Variant::Hash4Mapped => {
                let (slots, mask) = idx.mapped_slots().expect("mapped");
                index::find_tagged(slots, mask, img, path, index::sip(path))
            }
            _ => Some(k),
        };
        let e = found.ok_or("a path was not found")?;
        if e != k {
            return Err("a lookup found another entry".into());
        }
        match variant {
            Variant::Path4
            | Variant::Hash4
            | Variant::Dirrel4
            | Variant::Byid4
            | Variant::Hash4Sip
            | Variant::Hash4FnvTag
            | Variant::Hash4SipTag
            | Variant::Hash4SipResume
            | Variant::Hash4Mapped
            | Variant::ById4Map
            | Variant::ById4MapGaps
            | Variant::ById4MapShuffled => {
                let fd = fds.open(e, bit);
                acc.clear();
                loop {
                    let n = fds.read(img, fd, &mut buf);
                    calls += 1;
                    if n == 0 {
                        break;
                    }
                    acc.extend_from_slice(&buf[..n]);
                }
                fds.close(fd);
                calls += 2;
            }
            _ => {
                set_bit(read_set, bit);
                calls += copy_out(img, e, &mut buf, &mut acc);
            }
        }
        checksum = checksum.wrapping_add(file_hash(path, &acc));
        bytes += acc.len() as u64;
    }
    Ok((calls, bytes, checksum))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    use carboy_spike_0::pack;

    /// A tree with a flat folder, nested folders, an empty file, a file larger than the 64 KiB
    /// buffer, and names whose bytewise order and component order differ.
    fn image(name: &str) -> (PathBuf, PathBuf) {
        let root =
            std::env::temp_dir().join(format!("carboy-spike-0b-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let tree = root.join("tree");
        for (p, n) in [
            ("a/x.txt", 64),
            ("a/deep/y.txt", 200_000),
            ("a-b/z.txt", 0),
            ("b.txt", 3),
            ("c/d/e/f.txt", 7),
        ] {
            let f = tree.join(p);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(f, vec![b'x'; n]).unwrap();
        }
        fs::create_dir_all(tree.join("empty")).unwrap();
        let img = root.join("tree.img");
        pack(&tree, &img).unwrap();
        (root, img)
    }

    #[test]
    fn every_variant_reads_the_same_files_and_bytes() {
        let (root, path) = image("variants");
        let img = Image::open(&path).unwrap();
        let names = [
            "floor",
            "path4",
            "hash4",
            "dirrel4",
            "byid4",
            "fused-path1",
            "fused-hash1",
            "fused-dirrel1",
            "fused-byid1",
            "dirplus",
            "hash4-sip",
            "hash4-fnv-tag",
            "hash4-sip-tag",
            "hash4-sip-resume",
            "byid4-map",
            "byid4-map-gaps",
            "byid4-map-shuffled",
        ];
        for name in names {
            for threads in [1, 3] {
                if name == "dirplus" && threads > 1 {
                    continue;
                }
                let r = run(&img, Variant::parse(name).unwrap(), threads).unwrap();
                assert_eq!(r.checksum, img.checksum(), "{name} with {threads} threads");
                assert_eq!(r.files, 5, "{name}");
                assert_eq!(r.bytes, 64 + 200_000 + 3 + 7, "{name}");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_variant_makes_the_calls_it_says() {
        let (root, path) = image("calls");
        let img = Image::open(&path).unwrap();
        let calls = |v| run(&img, Variant::parse(v).unwrap(), 1).unwrap().calls;
        // 8 folders, the root included, 4 calls each. A file is opened, read until a read returns
        // nothing (one read for each 64 KiB chunk, and the empty one), and closed: 4 calls for
        // a small file, 3 for the empty one, 7 for the 200,000-byte one (4 chunks).
        let four = 8 * 4 + 4 + 7 + 3 + 4 + 4;
        assert_eq!(calls("path4"), four);
        assert_eq!(calls("byid4"), four);
        assert_eq!(calls("hash4-sip-resume"), four);
        assert_eq!(calls("byid4-map-shuffled"), four);
        // One call for each chunk of a file, and one for the empty file: 1 + 4 + 1 + 1 + 1.
        assert_eq!(calls("fused-hash1"), 8 * 4 + 8);
        // Three calls for each folder, and none for a file.
        assert_eq!(calls("dirplus"), 8 * 3);
        assert_eq!(calls("floor"), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_name_is_found_among_a_folders_entries_only() {
        let (root, path) = image("names");
        let img = Image::open(&path).unwrap();
        let idx = build_index(&img);
        let a = img.lookup(b"a").unwrap();
        let x = img.lookup(b"a/x.txt").unwrap();
        assert_eq!(idx.by_name(&img, Some(a), b"x.txt"), Some(x));
        assert_eq!(idx.by_name(&img, None, b"x.txt"), None);
        assert_eq!(idx.by_hash(&img, b"a/x.txt"), Some(x));
        assert_eq!(idx.by_hash(&img, b"a/nope"), None);
        fs::remove_dir_all(root).unwrap();
    }
}
