//! carboy's fakes and contracts, for carboy's own tests and for any product that uses carboy:
//!
//! - [`FakeTree`], a folder in memory that is a [`Source`] and fails on demand;
//! - [`MemSink`], an image written in memory, that can run out of space;
//! - [`Cases`], generated trees and damaged images, from a seed;
//! - [`mixed_tree`], a folder on disk with every shape a packed layout must hold (Unix only);
//! - [`check_source`] and [`check_sink`], the contracts every adapter of the ports passes.

#![warn(missing_docs)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use poet_vm_image::Kind;
use poet_vm_image::build::{
    Sink, SinkError, SinkErrorKind, Source, SourceEntry, SourceError, SourceErrorKind, SourceFile,
};

#[cfg(unix)]
mod mixed;
#[cfg(unix)]
pub use mixed::mixed_tree;

/// One node of a [`FakeTree`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    /// A file with its bytes and permission bits.
    File(Vec<u8>, u32),
    /// A folder with its permission bits.
    Folder(u32),
    /// A symlink with its target.
    Symlink(Vec<u8>),
    /// A FIFO with its permission bits.
    Fifo(u32),
    /// A socket's node with its permission bits.
    Socket(u32),
    /// Something an image does not hold, such as a device.
    Other,
}

/// Makes a node of `kind` ([`Kind::Fifo`] or [`Kind::Socket`]) at `at` with `mode`, as a
/// folder on the machine holds one. Any other kind is refused.
#[cfg(unix)]
pub fn make_node(at: &std::path::Path, kind: Kind, mode: u32) -> std::io::Result<()> {
    match kind {
        Kind::Fifo => make_fifo(at, mode),
        Kind::Socket => make_socket(at, mode),
        other => Err(std::io::Error::other(format!("{other:?} is not a node"))),
    }
}

/// Makes a FIFO at `at` with the system's `mkfifo`, which every Unix has.
#[cfg(unix)]
fn make_fifo(at: &std::path::Path, mode: u32) -> std::io::Result<()> {
    let made = std::process::Command::new("mkfifo").arg(at).status()?;
    if !made.success() {
        return Err(std::io::Error::other(format!(
            "mkfifo {}: {made}",
            at.display()
        )));
    }
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode))
}

/// Makes a socket's node at `at`: bound at a short path in `/tmp`, since a socket's path is
/// limited to about a hundred bytes, then moved into place. Nothing listens on it.
#[cfg(unix)]
fn make_socket(at: &std::path::Path, mode: u32) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let short = std::path::PathBuf::from(format!(
        "/tmp/ck-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&short);
    drop(std::os::unix::net::UnixListener::bind(&short)?);
    std::fs::rename(&short, at)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(mode))
}

/// How a [`FakeTree`] fails on demand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// Listing the folder fails with this kind.
    List(SourceErrorKind),
    /// Opening the file fails with this kind.
    Open(SourceErrorKind),
    /// Reading the file gives this many bytes more than its listing said, as a file written to
    /// while it is read.
    Grows(usize),
    /// Reading the file ends this many bytes early.
    Shrinks(usize),
}

/// A folder in memory. Paths are normalised and relative; the root is the empty path, and the
/// folders above every node exist.
#[derive(Debug, Clone, Default)]
pub struct FakeTree {
    nodes: BTreeMap<Vec<u8>, Node>,
    faults: BTreeMap<Vec<u8>, Fault>,
    stamps: BTreeMap<Vec<u8>, (u64, (i64, u32))>,
    times: BTreeMap<Vec<u8>, (i64, u32)>,
    clock: u64,
    /// The modification time every entry reports, unless [`FakeTree::set_modified`] gave it its
    /// own.
    pub modified: (i64, u32),
}

impl FakeTree {
    /// An empty folder.
    pub fn new() -> FakeTree {
        FakeTree::default()
    }

    /// Gives `path` an inode, kept once given, and a new change time, as a write on a real
    /// system does.
    fn stamp(&mut self, path: &[u8]) {
        self.clock += 1;
        let clock = self.clock;
        let at = self.stamps.entry(path.to_vec()).or_insert((clock, (0, 0)));
        at.1 = (clock as i64, 0);
    }

    fn parents(&mut self, path: &[u8]) {
        let mut at = 0;
        while let Some(i) = path[at..].iter().position(|&b| b == b'/') {
            let folder = path[..at + i].to_vec();
            if !self.nodes.contains_key(&folder) {
                self.stamp(&folder);
                self.nodes.insert(folder, Node::Folder(0o755));
            }
            at += i + 1;
        }
    }

    /// Adds a file, and its folders.
    pub fn file(&mut self, path: &[u8], bytes: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes
            .insert(path.to_vec(), Node::File(bytes.to_vec(), 0o644));
        self
    }

    /// Changes the bytes of the file `path` and keeps its times and inode, as a write within the
    /// same tick of a coarse file-system clock does. Only reading the file shows the change.
    pub fn rewrite_unseen(&mut self, path: &[u8], bytes: &[u8]) -> &mut FakeTree {
        if let Some(Node::File(b, _)) = self.nodes.get_mut(path) {
            *b = bytes.to_vec();
        }
        self
    }

    /// Adds a folder, and the folders above it.
    pub fn folder(&mut self, path: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes.insert(path.to_vec(), Node::Folder(0o755));
        self
    }

    /// Adds a symlink, and its folders.
    pub fn symlink(&mut self, path: &[u8], target: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes
            .insert(path.to_vec(), Node::Symlink(target.to_vec()));
        self
    }

    /// Adds a FIFO, and its folders.
    pub fn fifo(&mut self, path: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes.insert(path.to_vec(), Node::Fifo(0o644));
        self
    }

    /// Adds a socket's node, and its folders.
    pub fn socket(&mut self, path: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes.insert(path.to_vec(), Node::Socket(0o755));
        self
    }

    /// Adds something an image does not hold, such as a device.
    pub fn other(&mut self, path: &[u8]) -> &mut FakeTree {
        self.parents(path);
        self.stamp(path);
        self.nodes.insert(path.to_vec(), Node::Other);
        self
    }

    /// Gives the file or folder `path` the permission bits `mode`, and a new change time, as
    /// `chmod` does. A symlink's mode stays 0777.
    pub fn set_mode(&mut self, path: &[u8], mode: u32) -> &mut FakeTree {
        if let Some(Node::File(_, m) | Node::Folder(m) | Node::Fifo(m) | Node::Socket(m)) =
            self.nodes.get_mut(path)
        {
            *m = mode;
            self.stamp(path);
        }
        self
    }

    /// Gives `path` its own modification time, and a new change time, as setting a file's times
    /// does.
    pub fn set_modified(&mut self, path: &[u8], time: (i64, u32)) -> &mut FakeTree {
        if self.nodes.contains_key(path) {
            self.times.insert(path.to_vec(), time);
            self.stamp(path);
        }
        self
    }

    /// Makes `path` fail as `fault` says.
    pub fn fail(&mut self, path: &[u8], fault: Fault) -> &mut FakeTree {
        self.faults.insert(path.to_vec(), fault);
        self
    }

    /// Removes `path` and everything under it.
    pub fn remove(&mut self, path: &[u8]) -> &mut FakeTree {
        let mut under = path.to_vec();
        under.push(b'/');
        self.nodes
            .retain(|p, _| p.as_slice() != path && !p.starts_with(&under));
        self.stamps
            .retain(|p, _| p.as_slice() != path && !p.starts_with(&under));
        self.times
            .retain(|p, _| p.as_slice() != path && !p.starts_with(&under));
        self
    }

    /// Every node, by path.
    pub fn nodes(&self) -> &BTreeMap<Vec<u8>, Node> {
        &self.nodes
    }

    fn children(&self, folder: &[u8]) -> Vec<(&[u8], &Node)> {
        self.nodes
            .iter()
            .filter_map(|(p, n)| {
                let name = if folder.is_empty() {
                    p.as_slice()
                } else {
                    p.strip_prefix(folder)?.strip_prefix(b"/")?
                };
                (!name.is_empty() && !name.contains(&b'/')).then_some((name, n))
            })
            .collect()
    }

    /// Writes the tree into the folder `root` on the machine. Nodes of [`Node::Other`] are left
    /// out. Symlinks need a Unix system.
    pub fn write_to(&self, root: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        for (path, node) in &self.nodes {
            let at = root.join(String::from_utf8_lossy(path).as_ref());
            match node {
                Node::Folder(_) => std::fs::create_dir_all(&at)?,
                Node::File(bytes, _) => std::fs::write(&at, bytes)?,
                #[cfg(unix)]
                Node::Symlink(target) => {
                    use std::os::unix::ffi::OsStrExt;
                    std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(target), &at)?
                }
                #[cfg(unix)]
                Node::Fifo(mode) => make_fifo(&at, *mode)?,
                #[cfg(unix)]
                Node::Socket(mode) => make_socket(&at, *mode)?,
                _ => {}
            }
        }
        Ok(())
    }
}

fn err(kind: SourceErrorKind) -> SourceError {
    SourceError {
        kind,
        detail: format!("fake failure: {kind:?}"),
    }
}

struct FakeFile {
    bytes: Vec<u8>,
    at: usize,
}

impl SourceFile for FakeFile {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, SourceError> {
        let n = buf.len().min(self.bytes.len() - self.at);
        buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

impl Source for FakeTree {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        if let Some(Fault::List(kind)) = self.faults.get(path) {
            return Err(err(*kind));
        }
        if !path.is_empty() && !matches!(self.nodes.get(path), Some(Node::Folder(_))) {
            return Err(err(SourceErrorKind::NotFound));
        }
        Ok(self
            .children(path)
            .into_iter()
            .map(|(name, node)| {
                let (kind, mode, size) = match node {
                    Node::File(b, m) => (Some(Kind::File), *m, b.len() as u64),
                    Node::Folder(m) => (Some(Kind::Folder), *m, 0),
                    Node::Symlink(t) => (Some(Kind::Symlink), 0o777, t.len() as u64),
                    Node::Fifo(m) => (Some(Kind::Fifo), *m, 0),
                    Node::Socket(m) => (Some(Kind::Socket), *m, 0),
                    Node::Other => (None, 0o644, 0),
                };
                let full = if path.is_empty() {
                    name.to_vec()
                } else {
                    [path, b"/", name].concat()
                };
                let (inode, changed) = self.stamps.get(&full).copied().unwrap_or_default();
                SourceEntry {
                    name: name.to_vec(),
                    kind,
                    mode,
                    size,
                    modified: self.times.get(&full).copied().unwrap_or(self.modified),
                    changed,
                    inode,
                }
            })
            .collect())
    }

    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        let Some(Node::File(bytes, _)) = self.nodes.get(path) else {
            return Err(err(SourceErrorKind::NotFound));
        };
        let mut bytes = bytes.clone();
        match self.faults.get(path) {
            Some(Fault::Open(kind)) => return Err(err(*kind)),
            Some(Fault::Grows(n)) => bytes.extend(std::iter::repeat_n(b'+', *n)),
            Some(Fault::Shrinks(n)) => bytes.truncate(bytes.len().saturating_sub(*n)),
            _ => {}
        }
        Ok(Box::new(FakeFile { bytes, at: 0 }))
    }

    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        match self.nodes.get(path) {
            Some(Node::Symlink(t)) => Ok(t.clone()),
            _ => Err(err(SourceErrorKind::NotFound)),
        }
    }
}

/// An image written in memory. With a limit, a write past it fails as [`SinkErrorKind::Full`].
#[derive(Debug, Default)]
pub struct MemSink {
    bytes: Mutex<Vec<u8>>,
    limit: Option<u64>,
}

impl MemSink {
    /// A sink with no limit.
    pub fn new() -> MemSink {
        MemSink::default()
    }

    /// A sink that holds at most `limit` bytes.
    pub fn with_limit(limit: u64) -> MemSink {
        MemSink {
            bytes: Mutex::new(Vec::new()),
            limit: Some(limit),
        }
    }

    /// A copy of the bytes written so far.
    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.lock().unwrap().clone()
    }

    /// The bytes written.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes.into_inner().unwrap()
    }
}

impl Sink for MemSink {
    fn set_len(&self, len: u64) -> Result<(), SinkError> {
        if self.limit.is_some_and(|l| len > l) {
            return Err(SinkError {
                kind: SinkErrorKind::Full,
                detail: "fake disk full".into(),
            });
        }
        let mut b = self.bytes.lock().unwrap();
        b.clear();
        b.resize(len as usize, 0);
        Ok(())
    }

    fn write_at(&self, offset: u64, bytes: &[u8]) -> Result<(), SinkError> {
        let mut b = self.bytes.lock().unwrap();
        let end = offset as usize + bytes.len();
        if end > b.len() {
            return Err(SinkError {
                kind: SinkErrorKind::Io,
                detail: "write past the length set".into(),
            });
        }
        b[offset as usize..end].copy_from_slice(bytes);
        Ok(())
    }
}

/// Makes an image of `tree` in memory, on `threads` threads.
pub fn image_of(tree: &FakeTree, threads: usize) -> Vec<u8> {
    let sink = MemSink::new();
    poet_vm_image::build::snapshot_with(tree, &sink, threads).expect("snapshot of a fake tree");
    sink.into_bytes()
}

/// Generated cases from a seed: the same seed gives the same cases.
pub struct Cases {
    state: u64,
    portable: bool,
}

impl Cases {
    /// Cases from `seed`.
    pub fn new(seed: u64) -> Cases {
        Cases {
            state: seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1,
            portable: false,
        }
    }

    /// Cases from `seed` whose names any file system on the supported systems keeps as given:
    /// lowercase ASCII, so a case-insensitive or normalising file system changes none.
    pub fn portable(seed: u64) -> Cases {
        Cases {
            portable: true,
            ..Cases::new(seed)
        }
    }

    /// The next number.
    pub fn number(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.state = x;
        x
    }

    /// A number below `n`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.number() % n.max(1)
    }

    /// A valid name: mostly short ASCII, sometimes any bytes but `/` and NUL.
    pub fn name(&mut self) -> Vec<u8> {
        loop {
            let len = 1 + self.below(12) as usize;
            let name: Vec<u8> = if self.portable {
                (0..len)
                    .map(|_| b"abcdefghij_-012"[self.below(15) as usize])
                    .collect()
            } else if self.below(8) == 0 {
                (0..len)
                    .map(|_| 1 + self.below(254) as u8)
                    .filter(|&b| b != b'/')
                    .collect()
            } else {
                (0..len)
                    .map(|_| b"abcdefghij._-ABC012"[self.below(19) as usize])
                    .collect()
            };
            if poet_vm_image::valid_name(&name) {
                return name;
            }
        }
    }

    /// File content: mostly small, sometimes a page or more.
    pub fn content(&mut self) -> Vec<u8> {
        let len = match self.below(10) {
            0 => 0,
            1 => 16 * 1024 + self.below(40_000) as usize,
            _ => self.below(300) as usize,
        };
        (0..len).map(|_| self.number() as u8).collect()
    }

    /// A tree of up to `entries` entries, with nested folders, files, empty folders, symlinks that
    /// resolve, dangle, loop or leave, and something an image does not hold.
    pub fn tree(&mut self, entries: usize) -> FakeTree {
        let mut tree = FakeTree::new();
        let mut folders: Vec<Vec<u8>> = vec![Vec::new()];
        let mut all: Vec<Vec<u8>> = Vec::new();
        for _ in 0..entries {
            let parent = folders[self.below(folders.len() as u64) as usize].clone();
            let mut path = parent.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend(self.name());
            if tree.nodes.contains_key(&path) {
                continue;
            }
            match self.below(10) {
                0..=1 => {
                    tree.folder(&path);
                    folders.push(path.clone());
                }
                2 => {
                    let target = match (self.below(4), all.is_empty()) {
                        (0, _) => b"/etc/passwd".to_vec(),
                        (1, _) | (_, true) => b"no-such".to_vec(),
                        _ => {
                            let to = &all[self.below(all.len() as u64) as usize];
                            relative(&parent, to)
                        }
                    };
                    tree.symlink(&path, &target);
                }
                3 if self.below(4) == 0 => {
                    tree.other(&path);
                }
                4 if self.below(8) == 0 => {
                    if self.below(2) == 0 {
                        tree.fifo(&path);
                    } else {
                        tree.socket(&path);
                    }
                }
                _ => {
                    let c = self.content();
                    tree.file(&path, &c);
                }
            }
            all.push(path);
        }
        tree
    }

    /// `bytes` with a few of its bytes changed, or cut short.
    pub fn damage(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        if out.is_empty() {
            return out;
        }
        match self.below(4) {
            0 => out.truncate(self.below(out.len() as u64) as usize),
            _ => {
                for _ in 0..1 + self.below(8) {
                    let at = if self.below(2) == 0 {
                        // Aim at the header and the tables, where damage matters most.
                        self.below((out.len() as u64).min(4096)) as usize
                    } else {
                        self.below(out.len() as u64) as usize
                    };
                    out[at] = self.number() as u8;
                }
            }
        }
        out
    }
}

/// The relative path from folder `from` to `to`.
fn relative(from: &[u8], to: &[u8]) -> Vec<u8> {
    let depth = if from.is_empty() {
        0
    } else {
        from.iter().filter(|&&b| b == b'/').count() + 1
    };
    let mut out = Vec::new();
    for _ in 0..depth {
        out.extend_from_slice(b"../");
    }
    out.extend_from_slice(to);
    out
}

/// The contract of [`Source`]: `source` lists, opens and reads links exactly as `expected` holds
/// them, leaving out nothing an image holds. Panics with the first difference.
pub fn check_source(source: &dyn Source, expected: &FakeTree) {
    let mut folders = vec![Vec::new()];
    let mut seen = BTreeSet::new();
    while let Some(folder) = folders.pop() {
        let mut listed = source.list(&folder).expect("list a folder");
        listed.sort_by(|a, b| a.name.cmp(&b.name));
        let want: Vec<(&[u8], &Node)> = expected
            .children(&folder)
            .into_iter()
            .filter(|(_, n)| **n != Node::Other)
            .collect();
        let got: Vec<&[u8]> = listed
            .iter()
            .filter(|e| e.kind.is_some())
            .map(|e| e.name.as_slice())
            .collect();
        let names: Vec<&[u8]> = want.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            got,
            names,
            "listing of {:?}",
            String::from_utf8_lossy(&folder)
        );
        for e in listed.iter().filter(|e| e.kind.is_some()) {
            let mut path = folder.clone();
            if !path.is_empty() {
                path.push(b'/');
            }
            path.extend_from_slice(&e.name);
            match &expected.nodes[&path] {
                Node::Folder(_) => {
                    assert_eq!(e.kind, Some(Kind::Folder));
                    folders.push(path.clone());
                }
                Node::File(bytes, _) => {
                    assert_eq!(e.kind, Some(Kind::File));
                    assert_eq!(e.size, bytes.len() as u64);
                    let mut file = source.open(&path).expect("open a file");
                    let mut read = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let n = file.read(&mut buf).expect("read a file");
                        if n == 0 {
                            break;
                        }
                        read.extend_from_slice(&buf[..n]);
                    }
                    assert_eq!(
                        &read,
                        bytes,
                        "content of {:?}",
                        String::from_utf8_lossy(&path)
                    );
                }
                Node::Symlink(target) => {
                    assert_eq!(e.kind, Some(Kind::Symlink));
                    assert_eq!(&source.read_link(&path).expect("read a link"), target);
                }
                Node::Fifo(_) => assert_eq!(e.kind, Some(Kind::Fifo)),
                Node::Socket(_) => assert_eq!(e.kind, Some(Kind::Socket)),
                Node::Other => unreachable!(),
            }
            seen.insert(path);
        }
    }
    let missing = source
        .list(b"no/such/folder")
        .expect_err("a missing folder");
    assert_eq!(missing.kind, SourceErrorKind::NotFound);
}

/// The contract of [`Sink`]: a length set reads back as zeros, and writes land at their offsets.
/// `read_back` gives the bytes the sink holds.
pub fn check_sink(sink: &dyn Sink, read_back: &dyn Fn() -> Vec<u8>) {
    sink.set_len(40_000).expect("set the length");
    assert_eq!(read_back(), vec![0u8; 40_000]);
    sink.write_at(16_384, b"carboy").expect("write");
    sink.write_at(0, b"head").expect("write");
    let bytes = read_back();
    assert_eq!(&bytes[..4], b"head");
    assert_eq!(&bytes[16_384..16_390], b"carboy");
    assert_eq!(bytes.len(), 40_000);
}

/// A change journal in memory that merges, drops and loses events on demand. A test tells it what
/// changed, as a system's journal would see it.
#[derive(Default)]
pub struct FakeJournal {
    state: Mutex<JournalState>,
}

#[derive(Default)]
struct JournalState {
    id: u64,
    epoch: u64,
    events: Vec<(u64, poet_vm_image::journal::Dirty)>,
    drops: Vec<u64>,
    failing: bool,
    replay_ns: u64,
}

impl FakeJournal {
    /// A journal with no events.
    pub fn new() -> FakeJournal {
        FakeJournal::default()
    }

    fn push(&self, path: &[u8], subtree: bool) {
        let mut s = self.state.lock().unwrap();
        s.id += 1;
        let id = s.id;
        s.events.push((
            id,
            poet_vm_image::journal::Dirty {
                path: path.to_vec(),
                subtree,
            },
        ));
    }

    /// Records that the entries of `folder` changed.
    pub fn changed(&self, folder: &[u8]) {
        self.push(folder, false);
    }

    /// Records a merged event: something under `folder` changed, the journal does not say where.
    pub fn merged(&self, folder: &[u8]) {
        self.push(folder, true);
    }

    /// Records that events were dropped here.
    pub fn drop_events(&self) {
        let mut s = self.state.lock().unwrap();
        s.id += 1;
        let id = s.id;
        s.drops.push(id);
    }

    /// Loses the history: the journal is re-created, so every earlier token is another journal's.
    pub fn lose(&self) {
        let mut s = self.state.lock().unwrap();
        s.epoch += 1;
        s.events.clear();
        s.drops.clear();
    }

    /// Makes the journal unreadable, or readable again.
    pub fn set_failing(&self, failing: bool) {
        self.state.lock().unwrap().failing = failing;
    }

    /// Sets what replaying one event costs, in nanoseconds; 0, the default, never walks for it.
    pub fn set_replay_cost(&self, ns_per_event: u64) {
        self.state.lock().unwrap().replay_ns = ns_per_event;
    }

    /// Records `count` events outside the journal's folder: they move its position on, as other
    /// programs' changes move a system journal's, and are in no hint.
    pub fn elsewhere(&self, count: u64) {
        self.state.lock().unwrap().id += count;
    }
}

impl poet_vm_image::journal::Journal for FakeJournal {
    fn now(&self) -> Result<poet_vm_image::journal::Token, poet_vm_image::journal::JournalError> {
        let s = self.state.lock().unwrap();
        if s.failing {
            return Err(poet_vm_image::journal::JournalError {
                detail: "fake failure".into(),
            });
        }
        let mut t = s.epoch.to_le_bytes().to_vec();
        t.extend_from_slice(&s.id.to_le_bytes());
        Ok(poet_vm_image::journal::Token(t))
    }

    fn changes(
        &self,
        since: &poet_vm_image::journal::Token,
        entries: u64,
    ) -> poet_vm_image::journal::Hint {
        use poet_vm_image::journal::{Hint, WalkReason, walk_is_cheaper};
        let s = self.state.lock().unwrap();
        if s.failing {
            return Hint::Everything(WalkReason::Unavailable);
        }
        let Ok(bytes) = <[u8; 16]>::try_from(since.0.as_slice()) else {
            return Hint::Everything(WalkReason::Rewound);
        };
        let epoch = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let from = u64::from_le_bytes(bytes[8..].try_into().unwrap());
        if epoch != s.epoch || from > s.id {
            return Hint::Everything(WalkReason::Rewound);
        }
        if walk_is_cheaper(s.id - from, s.replay_ns, entries) {
            return Hint::Everything(WalkReason::Behind);
        }
        if s.drops.iter().any(|&d| d > from) {
            return Hint::Everything(WalkReason::Dropped);
        }
        Hint::Folders(
            s.events
                .iter()
                .filter(|(id, _)| *id > from)
                .map(|(_, d)| d.clone())
                .collect(),
        )
    }
}

/// How long [`check_journal`] waits for a journal to record a change.
pub const JOURNAL_SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// Whether `hint` covers a change of the entries of `folder`.
pub fn covers(hint: &poet_vm_image::journal::Hint, folder: &[u8]) -> bool {
    use poet_vm_image::journal::Hint;
    match hint {
        Hint::Everything(_) => true,
        Hint::Folders(dirty) => dirty.iter().any(|d| {
            d.path == folder
                || (d.subtree
                    && (d.path.is_empty()
                        || (folder.starts_with(&d.path)
                            && folder.get(d.path.len()) == Some(&b'/'))))
        }),
    }
}

/// The contract every [`carboy::journal::Journal`] passes. `change(i)`, for `i` from 0 to 6, makes the `i`th change
/// in the journal's folder and returns the folder whose entries it changed; the journal must cover
/// it in the hint since a token taken just before, within [`JOURNAL_SETTLE`] (a system's journal
/// records a change a little after it is made, and never before its token), and a token that is
/// not its own must give a walk, never an error.
pub fn check_journal(
    journal: &dyn poet_vm_image::journal::Journal,
    change: &mut dyn FnMut(u32) -> Vec<u8>,
) {
    use poet_vm_image::journal::{Hint, Token};
    for i in 0..6 {
        let before = journal.now().expect("a token");
        let folder = change(i);
        let start = std::time::Instant::now();
        let mut hint = journal.changes(&before, u64::MAX);
        while !covers(&hint, &folder) && start.elapsed() < JOURNAL_SETTLE {
            std::thread::sleep(std::time::Duration::from_millis(20));
            hint = journal.changes(&before, u64::MAX);
        }
        assert!(
            covers(&hint, &folder),
            "change {i} in {:?} is not in {hint:?}",
            String::from_utf8_lossy(&folder)
        );
    }
    let foreign = Token(b"not this journal's token".to_vec());
    assert!(
        matches!(journal.changes(&foreign, u64::MAX), Hint::Everything(_)),
        "a foreign token gives a walk"
    );
    // Whatever the walk the caller gives, even of nothing, a change is covered: replayed, or
    // walked as behind.
    let before = journal.now().expect("a token");
    let folder = change(6);
    let start = std::time::Instant::now();
    let mut hint = journal.changes(&before, 0);
    while matches!(hint, Hint::Folders(ref f) if f.is_empty()) && start.elapsed() < JOURNAL_SETTLE {
        std::thread::sleep(std::time::Duration::from_millis(20));
        hint = journal.changes(&before, 0);
    }
    assert!(
        covers(&hint, &folder),
        "change 6 in {:?} is not in {hint:?}",
        String::from_utf8_lossy(&folder)
    );
}
