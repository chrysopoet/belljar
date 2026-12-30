//! carboy spike 0 (carboy ADR 0002): a throwaway image format, the work a sentry would do to
//! answer `getdents`, `open`, `read` and `close` from it, and the same calls made on the host.
//!
//! The format is thrown away when carboy's step 1 decides the real one.

#![warn(missing_docs)]

use std::cmp::Ordering;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use memmap2::Mmap;

const MAGIC: &[u8; 4] = b"CBY0";
const HEADER_LEN: usize = 56;
const ENTRY_LEN: usize = 32;
const DATA_ALIGN: u64 = 4096;
const BUF_LEN: usize = 64 * 1024;

/// What a spike call can fail with. Matched by variant, never by text.
#[derive(Debug)]
pub enum Error {
    /// The host's file system failed.
    Io(io::Error),
    /// The image is not in this format, or is damaged.
    BadImage(&'static str),
    /// No entry has this path.
    NotFound,
    /// The path is a directory where a file was asked for, or the other way round.
    WrongKind,
    /// The file descriptor is not open.
    BadFd,
    /// The bytes read do not match the checksum recorded when the image was packed.
    ChecksumMismatch {
        /// Recorded in the image.
        expected: u64,
        /// Read now.
        actual: u64,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "file system: {e}"),
            Error::BadImage(why) => write!(f, "bad image: {why}"),
            Error::NotFound => write!(f, "no such entry"),
            Error::WrongKind => write!(f, "wrong kind of entry"),
            Error::BadFd => write!(f, "file descriptor not open"),
            Error::ChecksumMismatch { expected, actual } => {
                write!(f, "checksum {actual:016x} read, {expected:016x} packed")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

/// The kind of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A regular file.
    File = 0,
    /// A directory.
    Dir = 1,
    /// A symbolic link; its target is its data. Not read by the spike.
    Symlink = 2,
}

/// Compares two relative paths component by component, so a directory's whole subtree sorts
/// right after it (`a`, `a/b`, `a-b`; bytewise, `a-b` would fall between `a` and `a/b`).
pub fn compare_paths(a: &[u8], b: &[u8]) -> Ordering {
    let mut x = a.split(|&c| c == b'/');
    let mut y = b.split(|&c| c == b'/');
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => match p.cmp(q) {
                Ordering::Equal => continue,
                o => return o,
            },
        }
    }
}

/// The hash of one file, from its path and its bytes. Files are combined by adding their
/// hashes, so the order a walk visits them in does not change the total.
pub fn file_hash(path: &[u8], bytes: &[u8]) -> u64 {
    const P: u64 = 0x0000_0100_0000_01b3;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in path {
        h = (h ^ b as u64).wrapping_mul(P);
    }
    let (words, tail) = bytes.as_chunks::<8>();
    for c in words {
        h = (h ^ u64::from_le_bytes(*c)).wrapping_mul(P).rotate_left(29);
    }
    for &b in tail {
        h = (h ^ b as u64).wrapping_mul(P);
    }
    h ^ bytes.len() as u64
}

struct Packed {
    path: Vec<u8>,
    kind: Kind,
    mode: u32,
    host: PathBuf,
    size: u64,
    end: usize,
}

fn collect(rel: &[u8], host: &Path, out: &mut Vec<Packed>) -> Result<(), Error> {
    let mut children: Vec<(Vec<u8>, PathBuf)> = fs::read_dir(host)?
        .map(|e| {
            let e = e?;
            Ok((e.file_name().into_encoded_bytes(), e.path()))
        })
        .collect::<Result<_, io::Error>>()?;
    children.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, child) in children {
        let mut path = rel.to_vec();
        if !path.is_empty() {
            path.push(b'/');
        }
        path.extend_from_slice(&name);
        let meta = fs::symlink_metadata(&child)?;
        let mode = mode_of(&meta);
        let ft = meta.file_type();
        if ft.is_dir() {
            let at = out.len();
            out.push(Packed {
                path: path.clone(),
                kind: Kind::Dir,
                mode,
                host: child.clone(),
                size: 0,
                end: 0,
            });
            collect(&path, &child, out)?;
            out[at].end = out.len();
        } else if ft.is_symlink() {
            let target = fs::read_link(&child)?.into_os_string().into_encoded_bytes();
            out.push(Packed {
                path,
                kind: Kind::Symlink,
                mode,
                host: child,
                size: target.len() as u64,
                end: 0,
            });
        } else if ft.is_file() {
            out.push(Packed {
                path,
                kind: Kind::File,
                mode,
                host: child,
                size: meta.len(),
                end: 0,
            });
        }
    }
    Ok(())
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode()
}

#[cfg(not(unix))]
fn mode_of(meta: &fs::Metadata) -> u32 {
    if meta.permissions().readonly() {
        0o444
    } else {
        0o644
    }
}

/// What `pack` wrote.
#[derive(Debug, Clone, Copy)]
pub struct PackReport {
    /// Entries in the image: files, directories and links.
    pub entries: usize,
    /// Size of the image, in bytes.
    pub image_bytes: u64,
    /// The sum of every file's hash.
    pub checksum: u64,
}

/// Packs the folder `tree` into the image file `image`, written to a temporary file and renamed.
///
/// Layout: a header; a table of entries sorted by [`compare_paths`] (a directory's `size` is the
/// index past its subtree); the names; the file data in table order, from a 4 KiB boundary.
pub fn pack(tree: &Path, image: &Path) -> Result<PackReport, Error> {
    let mut entries = Vec::new();
    collect(b"", tree, &mut entries)?;
    let n = entries.len();
    let names_off = (HEADER_LEN + n * ENTRY_LEN) as u64;
    let names_len: u64 = entries.iter().map(|e| e.path.len() as u64).sum();
    let data_off = (names_off + names_len).div_ceil(DATA_ALIGN) * DATA_ALIGN;

    let mut table = Vec::with_capacity(n * ENTRY_LEN);
    let mut names = Vec::with_capacity(names_len as usize);
    let mut data = Vec::new();
    let mut checksum: u64 = 0;
    for e in &entries {
        let name_off = names.len() as u32;
        names.extend_from_slice(&e.path);
        let at = data.len() as u64;
        let size = match e.kind {
            Kind::Dir => e.end as u64,
            Kind::File => {
                let bytes = fs::read(&e.host)?;
                checksum = checksum.wrapping_add(file_hash(&e.path, &bytes));
                data.extend_from_slice(&bytes);
                bytes.len() as u64
            }
            Kind::Symlink => {
                let target = fs::read_link(&e.host)?
                    .into_os_string()
                    .into_encoded_bytes();
                data.extend_from_slice(&target);
                e.size
            }
        };
        table.extend_from_slice(&name_off.to_le_bytes());
        table.extend_from_slice(&(e.path.len() as u32).to_le_bytes());
        table.push(e.kind as u8);
        table.extend_from_slice(&[0, 0, 0]);
        table.extend_from_slice(&e.mode.to_le_bytes());
        table.extend_from_slice(&size.to_le_bytes());
        table.extend_from_slice(&at.to_le_bytes());
    }

    let mut header = Vec::with_capacity(HEADER_LEN);
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&1u32.to_le_bytes());
    header.extend_from_slice(&(n as u64).to_le_bytes());
    header.extend_from_slice(&names_off.to_le_bytes());
    header.extend_from_slice(&names_len.to_le_bytes());
    header.extend_from_slice(&data_off.to_le_bytes());
    header.extend_from_slice(&(data.len() as u64).to_le_bytes());
    header.extend_from_slice(&checksum.to_le_bytes());
    debug_assert_eq!(header.len(), HEADER_LEN);

    let tmp = image.with_extension("tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(&header)?;
        f.write_all(&table)?;
        f.write_all(&names)?;
        let pad = data_off - (names_off + names_len);
        f.write_all(&vec![0u8; pad as usize])?;
        f.write_all(&data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, image)?;
    Ok(PackReport {
        entries: n,
        image_bytes: data_off + data.len() as u64,
        checksum,
    })
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// A mapped image.
pub struct Image {
    map: Mmap,
    n: usize,
    names_off: usize,
    data_off: usize,
    checksum: u64,
}

/// One entry of the table.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    name_off: usize,
    name_len: usize,
    /// Its kind.
    pub kind: Kind,
    /// For a file or link, its size; for a directory, the index past its subtree.
    pub size: u64,
    data_at: u64,
}

impl Image {
    /// Maps the image at `path` and checks its header and table bounds.
    pub fn open(path: &Path) -> Result<Image, Error> {
        let file = File::open(path)?;
        // SAFETY: the image is never written after `pack` renames it into place; the spike maps
        // only images it packed.
        let map = unsafe { Mmap::map(&file)? };
        if map.len() < HEADER_LEN || &map[..4] != MAGIC {
            return Err(Error::BadImage("no header"));
        }
        if u32_at(&map, 4) != 1 {
            return Err(Error::BadImage("unknown version"));
        }
        let n = usize::try_from(u64_at(&map, 8)).map_err(|_| Error::BadImage("entry count"))?;
        let names_off = u64_at(&map, 16) as usize;
        let names_len = u64_at(&map, 24) as usize;
        let data_off = u64_at(&map, 32) as usize;
        let data_len = u64_at(&map, 40) as usize;
        let checksum = u64_at(&map, 48);
        let table_end = n
            .checked_mul(ENTRY_LEN)
            .and_then(|t| t.checked_add(HEADER_LEN));
        let ok = table_end == Some(names_off)
            && names_off
                .checked_add(names_len)
                .is_some_and(|e| e <= data_off)
            && data_off.checked_add(data_len) == Some(map.len());
        if !ok {
            return Err(Error::BadImage("bounds"));
        }
        let image = Image {
            map,
            n,
            names_off,
            data_off,
            checksum,
        };
        for i in 0..n {
            let e = image.entry(i);
            let name_ok = e
                .name_off
                .checked_add(e.name_len)
                .is_some_and(|x| x <= names_len);
            let data_ok = match e.kind {
                Kind::Dir => (e.size as usize) > i && (e.size as usize) <= n,
                _ => e
                    .data_at
                    .checked_add(e.size)
                    .is_some_and(|x| x <= data_len as u64),
            };
            if !name_ok || !data_ok {
                return Err(Error::BadImage("entry"));
            }
        }
        Ok(image)
    }

    /// The number of entries.
    pub fn len(&self) -> usize {
        self.n
    }

    /// Whether the image has no entries.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The checksum recorded when the image was packed.
    pub fn checksum(&self) -> u64 {
        self.checksum
    }

    /// The entry at `i`.
    pub fn entry(&self, i: usize) -> Entry {
        let at = HEADER_LEN + i * ENTRY_LEN;
        let b = &self.map[at..at + ENTRY_LEN];
        let kind = match b[8] {
            0 => Kind::File,
            1 => Kind::Dir,
            _ => Kind::Symlink,
        };
        Entry {
            name_off: u32_at(b, 0) as usize,
            name_len: u32_at(b, 4) as usize,
            kind,
            size: u64_at(b, 16),
            data_at: u64_at(b, 24),
        }
    }

    /// The full path of entry `i`.
    pub fn path(&self, i: usize) -> &[u8] {
        let e = self.entry(i);
        let at = self.names_off + e.name_off;
        &self.map[at..at + e.name_len]
    }

    /// The last component of entry `i`'s path.
    pub fn name(&self, i: usize) -> &[u8] {
        let p = self.path(i);
        match p.iter().rposition(|&c| c == b'/') {
            Some(at) => &p[at + 1..],
            None => p,
        }
    }

    /// The data of entry `i`.
    pub fn data(&self, i: usize) -> &[u8] {
        let e = self.entry(i);
        let at = self.data_off + e.data_at as usize;
        &self.map[at..at + e.size as usize]
    }

    /// Finds `path` by binary search in the table. The empty path is the root, which has no entry.
    pub fn lookup(&self, path: &[u8]) -> Result<usize, Error> {
        let (mut lo, mut hi) = (0, self.n);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            match compare_paths(self.path(mid), path) {
                Ordering::Less => lo = mid + 1,
                Ordering::Greater => hi = mid,
                Ordering::Equal => return Ok(mid),
            }
        }
        Err(Error::NotFound)
    }

    /// The index range of the subtree of `dir`, or of the whole tree for `None` (the root).
    fn subtree(&self, dir: Option<usize>) -> (usize, usize) {
        match dir {
            None => (0, self.n),
            Some(i) => (i + 1, self.entry(i).size as usize),
        }
    }
}

/// The calls a walk and read make, either answered by the host's file system or by a sentry over
/// a mapped image.
pub trait Files {
    /// Lists the directory at `path` (relative; empty for the root): each child's name and kind.
    /// Counts as the calls it takes: open, two `getdents`, close.
    fn list(&mut self, path: &[u8], out: &mut Vec<(Vec<u8>, Kind)>) -> Result<(), Error>;
    /// Opens the file at `path` and gives a file descriptor.
    fn open(&mut self, path: &[u8]) -> Result<usize, Error>;
    /// Reads from `fd` into `buf`; 0 at the end.
    fn read(&mut self, fd: usize, buf: &mut [u8]) -> Result<usize, Error>;
    /// Closes `fd`.
    fn close(&mut self, fd: usize) -> Result<(), Error>;
    /// The calls made so far.
    fn calls(&self) -> u64;
}

/// The host's own calls, through `std::fs`.
pub struct Host {
    root: PathBuf,
    fds: Vec<Option<File>>,
    free: Vec<usize>,
    calls: u64,
}

impl Host {
    /// Calls on the tree at `root`.
    pub fn new(root: &Path) -> Host {
        Host {
            root: root.to_path_buf(),
            fds: Vec::new(),
            free: Vec::new(),
            calls: 0,
        }
    }

    fn full(&self, path: &[u8]) -> PathBuf {
        // SAFETY: a host walk builds every path from names `Host::list` took with
        // `into_encoded_bytes`, joined by `/`, so the bytes are valid encoded bytes.
        let rel = unsafe { std::ffi::OsStr::from_encoded_bytes_unchecked(path) };
        self.root.join(rel)
    }
}

impl Files for Host {
    fn list(&mut self, path: &[u8], out: &mut Vec<(Vec<u8>, Kind)>) -> Result<(), Error> {
        out.clear();
        self.calls += 4;
        for e in fs::read_dir(self.full(path))? {
            let e = e?;
            let t = e.file_type()?;
            let kind = if t.is_dir() {
                Kind::Dir
            } else if t.is_symlink() {
                Kind::Symlink
            } else {
                Kind::File
            };
            out.push((e.file_name().into_encoded_bytes(), kind));
        }
        Ok(())
    }

    fn open(&mut self, path: &[u8]) -> Result<usize, Error> {
        self.calls += 1;
        let f = File::open(self.full(path))?;
        Ok(match self.free.pop() {
            Some(fd) => {
                self.fds[fd] = Some(f);
                fd
            }
            None => {
                self.fds.push(Some(f));
                self.fds.len() - 1
            }
        })
    }

    fn read(&mut self, fd: usize, buf: &mut [u8]) -> Result<usize, Error> {
        self.calls += 1;
        let f = self
            .fds
            .get_mut(fd)
            .and_then(Option::as_mut)
            .ok_or(Error::BadFd)?;
        Ok(f.read(buf)?)
    }

    fn close(&mut self, fd: usize) -> Result<(), Error> {
        self.calls += 1;
        let f = self
            .fds
            .get_mut(fd)
            .and_then(Option::take)
            .ok_or(Error::BadFd)?;
        drop(f);
        self.free.push(fd);
        Ok(())
    }

    fn calls(&self) -> u64 {
        self.calls
    }
}

struct Open {
    entry: usize,
    pos: usize,
}

/// The work a sentry does to answer the same calls from a mapped image.
pub struct Sentry {
    image: Image,
    fds: Vec<Option<Open>>,
    free: Vec<usize>,
    read_set: Option<Vec<u64>>,
    calls: u64,
}

impl Sentry {
    /// A sentry over `image`; `read_set` turns the bit set on each open on or off.
    pub fn new(image: Image, read_set: bool) -> Sentry {
        let words = image.len().div_ceil(64);
        Sentry {
            image,
            fds: Vec::new(),
            free: Vec::new(),
            read_set: read_set.then(|| vec![0u64; words]),
            calls: 0,
        }
    }

    /// The image it answers from.
    pub fn image(&self) -> &Image {
        &self.image
    }

    /// How many entries the read set holds.
    pub fn read_count(&self) -> Option<u64> {
        self.read_set
            .as_ref()
            .map(|s| s.iter().map(|w| w.count_ones() as u64).sum())
    }
}

impl Files for Sentry {
    fn list(&mut self, path: &[u8], out: &mut Vec<(Vec<u8>, Kind)>) -> Result<(), Error> {
        out.clear();
        self.calls += 4;
        let dir = if path.is_empty() {
            None
        } else {
            let i = self.image.lookup(path)?;
            if self.image.entry(i).kind != Kind::Dir {
                return Err(Error::WrongKind);
            }
            Some(i)
        };
        let (mut j, end) = self.image.subtree(dir);
        while j < end {
            let e = self.image.entry(j);
            out.push((self.image.name(j).to_vec(), e.kind));
            j = if e.kind == Kind::Dir {
                e.size as usize
            } else {
                j + 1
            };
        }
        Ok(())
    }

    fn open(&mut self, path: &[u8]) -> Result<usize, Error> {
        self.calls += 1;
        let i = self.image.lookup(path)?;
        if self.image.entry(i).kind != Kind::File {
            return Err(Error::WrongKind);
        }
        if let Some(set) = self.read_set.as_mut() {
            set[i / 64] |= 1 << (i % 64);
        }
        let o = Open { entry: i, pos: 0 };
        Ok(match self.free.pop() {
            Some(fd) => {
                self.fds[fd] = Some(o);
                fd
            }
            None => {
                self.fds.push(Some(o));
                self.fds.len() - 1
            }
        })
    }

    fn read(&mut self, fd: usize, buf: &mut [u8]) -> Result<usize, Error> {
        self.calls += 1;
        let o = self
            .fds
            .get_mut(fd)
            .and_then(Option::as_mut)
            .ok_or(Error::BadFd)?;
        let data = self.image.data(o.entry);
        let n = (data.len() - o.pos).min(buf.len());
        buf[..n].copy_from_slice(&data[o.pos..o.pos + n]);
        o.pos += n;
        Ok(n)
    }

    fn close(&mut self, fd: usize) -> Result<(), Error> {
        self.calls += 1;
        self.fds
            .get_mut(fd)
            .and_then(Option::take)
            .ok_or(Error::BadFd)?;
        self.free.push(fd);
        Ok(())
    }

    fn calls(&self) -> u64 {
        self.calls
    }
}

/// What a walk and read gave.
#[derive(Debug, Clone, Copy)]
pub struct ReadReport {
    /// Files read.
    pub files: u64,
    /// Directories listed, the root included.
    pub dirs: u64,
    /// Bytes read.
    pub bytes: u64,
    /// The sum of every file's hash.
    pub checksum: u64,
    /// Calls made: four for each directory (open, two `getdents`, close), one for each open,
    /// read and close.
    pub calls: u64,
    /// Time to list every directory, in milliseconds.
    pub walk_ms: f64,
    /// Time to list every directory and read every file, in milliseconds.
    pub total_ms: f64,
}

/// Lists every directory from the root down, then opens, reads to the end and closes every
/// regular file (links are not followed),
/// in the order the walk found them, on one thread.
pub fn walk_and_read(files: &mut dyn Files) -> Result<ReadReport, Error> {
    let start = Instant::now();
    let mut stack: Vec<Vec<u8>> = vec![Vec::new()];
    let mut found: Vec<Vec<u8>> = Vec::new();
    let mut children = Vec::new();
    let mut dirs = 0;
    while let Some(dir) = stack.pop() {
        files.list(&dir, &mut children)?;
        dirs += 1;
        for (name, kind) in children.drain(..) {
            let mut path = dir.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(&name);
            match kind {
                Kind::Dir => stack.push(path),
                Kind::File => found.push(path),
                Kind::Symlink => {}
            }
        }
    }
    let walk_ms = start.elapsed().as_secs_f64() * 1e3;

    let mut buf = vec![0u8; BUF_LEN];
    let mut bytes = 0u64;
    let mut checksum = 0u64;
    let mut whole = Vec::new();
    for path in &found {
        let fd = files.open(path)?;
        whole.clear();
        loop {
            let n = files.read(fd, &mut buf)?;
            if n == 0 {
                break;
            }
            whole.extend_from_slice(&buf[..n]);
        }
        files.close(fd)?;
        bytes += whole.len() as u64;
        checksum = checksum.wrapping_add(file_hash(path, &whole));
    }
    let total_ms = start.elapsed().as_secs_f64() * 1e3;
    Ok(ReadReport {
        files: found.len() as u64,
        dirs,
        bytes,
        checksum,
        calls: files.calls(),
        walk_ms,
        total_ms,
    })
}
