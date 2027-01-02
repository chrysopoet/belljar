//! Building an image: `snapshot` lists a folder through the [`Source`] port, reads its files on
//! several threads, splitting the work by file (ADR k7qa), and writes the image through
//! the [`Sink`] port. The same folder gives the same bytes and the same root digest on every run,
//! whatever the number of threads.

use std::boxed::Box;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::vec::Vec;

use sha2::{Digest, Sha256};

use crate::format::*;

/// A Linux page on the machine a process VM defines: the rest of a large file's last one is zero
/// in an image (ADR k7qa).
const LINUX_PAGE: u64 = 4 * 1024;
use crate::image::{Holder, Image, Number, valid_name};
use crate::journal::{Hint, Untrusted};
use crate::sip;

/// One entry of a folder, as a [`Source`] lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceEntry {
    /// Its name: one path component, as bytes.
    pub name: Vec<u8>,
    /// What it is; `None` for what an image does not hold (a device, or a kind the system does
    /// not name), which a snapshot leaves out and names in [`Snapshot::skipped`].
    pub kind: Option<Kind>,
    /// The POSIX permission bits.
    pub mode: u32,
    /// A file's length in bytes.
    pub size: u64,
    /// The modification time, in seconds and nanoseconds since the Unix epoch.
    pub modified: (i64, u32),
    /// The change time (`ctime`), which a program cannot set, in seconds and nanoseconds.
    pub changed: (i64, u32),
    /// The host's inode number, or 0 where the system has none.
    pub inode: u64,
}

/// Why a [`Source`] could not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceErrorKind {
    /// The path is not there, such as a file removed while the folder was read.
    NotFound,
    /// The system refused access.
    Denied,
    /// A name cannot be given as bytes on this system.
    UnsupportedName,
    /// Any other failure of the system.
    Io,
}

/// A failure of a [`Source`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceError {
    /// What a caller can act on.
    pub kind: SourceErrorKind,
    /// The system's words, for a person.
    pub detail: String,
}

/// Why a [`Sink`] could not write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkErrorKind {
    /// No space is left.
    Full,
    /// Any other failure of the system.
    Io,
}

/// A failure of a [`Sink`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkError {
    /// What a caller can act on.
    pub kind: SinkErrorKind,
    /// The system's words, for a person.
    pub detail: String,
}

/// The folder an image is made from. Paths are normalised, relative to its root, and the root is
/// the empty path. Called from several threads at once.
pub trait Source: Sync {
    /// The entries of the folder at `path`, in any order.
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError>;
    /// Opens the file at `path` for reading from its start.
    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError>;
    /// The target of the symlink at `path`.
    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError>;
    /// The file of a shared image that the file at `path` is, when the source shows one: the
    /// image then takes its bytes and digest from that shared image, in place, unread
    /// ([`snapshot_shared`]). `None`, the default, for a file whose bytes the source gives.
    fn shared(&self, _path: &[u8]) -> Option<SharedRef> {
        None
    }
}

/// A file of a shared image: the index of the image in the list given to the build, and the
/// file's entry number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedRef {
    /// The shared image's index in the list given to [`snapshot_shared`] or [`refresh_shared`].
    pub image: u16,
    /// The file's entry number in that image.
    pub number: Number,
}

/// A file of a [`Source`], open for reading.
pub trait SourceFile {
    /// Copies the next bytes into `buf`, and returns how many; 0 only at the end of the file.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, SourceError>;
}

/// Where an image is written. Called from several threads at once.
pub trait Sink: Sync {
    /// Makes the image `len` bytes long, every byte zero.
    fn set_len(&self, len: u64) -> Result<(), SinkError>;
    /// Writes `bytes` at `offset`, which lies within the length set.
    fn write_at(&self, offset: u64, bytes: &[u8]) -> Result<(), SinkError>;
}

/// Why a snapshot failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// The source failed on `path`.
    Source {
        /// The path, relative to the folder.
        path: Vec<u8>,
        /// The source's failure.
        error: SourceError,
    },
    /// The sink failed.
    Sink(SinkError),
    /// A file's length changed while it was read, so the folder was being written to. Taking the
    /// snapshot again gives a consistent one.
    Changed {
        /// The file.
        path: Vec<u8>,
    },
    /// The source gave a name that cannot be a path component: empty, `.`, `..`, or holding `/`
    /// or NUL, or the same name twice in one folder.
    BadName {
        /// The folder.
        folder: Vec<u8>,
        /// The name.
        name: Vec<u8>,
    },
    /// The folder holds more entries, or longer paths, than the format can.
    TooLarge,
    /// The previous image of a refresh is damaged, or was opened without its base.
    PreviousDamaged,
    /// The shared image of this index is not whole (it has a base or shared images of its own),
    /// or more shared images were given than an image can name ([`crate::MAX_SHARED`]).
    SharedNotWhole {
        /// The index in the list given.
        index: usize,
    },
    /// The source named a file of a shared image that is not there, is not a file, or has
    /// another length than the source listed for `path`.
    SharedMismatch {
        /// The path, relative to the folder.
        path: Vec<u8>,
    },
}

impl core::fmt::Display for BuildError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let show = |p: &[u8]| String::from_utf8_lossy(p).into_owned();
        match self {
            BuildError::Source { path, error } => {
                write!(f, "reading '{}' failed: {}", show(path), error.detail)
            }
            BuildError::Sink(e) => write!(f, "writing the image failed: {}", e.detail),
            BuildError::Changed { path } => {
                write!(f, "'{}' changed while it was read", show(path))
            }
            BuildError::BadName { folder, name } => write!(
                f,
                "folder '{}' holds a name that cannot be a path component: {:?}",
                show(folder),
                show(name)
            ),
            BuildError::TooLarge => write!(f, "the folder is too large for the image format"),
            BuildError::PreviousDamaged => {
                write!(
                    f,
                    "the previous image is damaged, or was opened without its base"
                )
            }
            BuildError::SharedNotWhole { index } => write!(
                f,
                "shared image {index} is not a whole image, or there are too many"
            ),
            BuildError::SharedMismatch { path } => write!(
                f,
                "'{}' names a file of a shared image that does not match it",
                show(path)
            ),
        }
    }
}

impl std::error::Error for BuildError {}

/// What a snapshot or a refresh made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The image's root digest.
    pub digest: [u8; 32],
    /// Its entries, the root included.
    pub entries: u32,
    /// Its length in bytes.
    pub len: u64,
    /// The paths left out because an image cannot hold what they are, in path order.
    pub skipped: Vec<Vec<u8>>,
    /// The root digest of the base image whose data it uses, if it uses one; the caller keeps
    /// that image while this one is used.
    pub base: Option<[u8; 32]>,
    /// The files whose bytes were read from the source.
    pub files_read: u64,
    /// The files whose bytes and digest came from the previous image, unread.
    pub files_kept: u64,
    /// The files whose bytes and digest are in a shared image, unread and not copied.
    pub files_shared: u64,
}

/// The image a refresh starts from, and when it was written: a file modified within
/// [`RACY_SECONDS`] before that time is read again, since a change in the same tick of the
/// file system's clock leaves its time unchanged.
#[derive(Clone, Copy)]
pub struct Previous<'p, 'a> {
    /// The image, opened on its base if it has one.
    pub image: &'p Image<'a>,
    /// When the image was written, in seconds and nanoseconds since the Unix epoch.
    pub written: (i64, u32),
}

/// The seconds before an image was written in which a file's modification is not trusted to
/// show in its time.
pub const RACY_SECONDS: i64 = 2;

/// What a refresh did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    /// Nothing changed: no entry, time, mode or content differs. Nothing was written, and the
    /// previous image stays current.
    Unchanged,
    /// A new image was written.
    Made(Snapshot),
}

/// How a file's bytes reach the new image.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    /// Read from the source.
    Read,
    /// Left where they are in the base, at this offset of its data.
    InBase(u64),
    /// Copied from the previous image's entry with this number.
    Copy(Number),
    /// Left where they are in the shared image of this index, at this offset of its data.
    InShared(u16, u64),
}

struct Node {
    path: Vec<u8>,
    kind: Kind,
    mode: u32,
    size: u64,
    modified: (i64, u32),
    inode: u64,
    changed: (i64, u32),
    parent: u32,
    first: u32,
    count: u32,
    number: Number,
    work: Work,
    data: u64,
    digest: [u8; 32],
}

const CHUNK: usize = 256;
const READ_BUF: usize = 1 << 20;

fn join(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(folder.len() + 1 + name.len());
    if !folder.is_empty() {
        p.extend_from_slice(folder);
        p.push(b'/');
    }
    p.extend_from_slice(name);
    p
}

/// The number of threads a snapshot uses: what the machine offers.
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Makes an image of `source` in `sink`, on as many threads as the machine offers.
pub fn snapshot(source: &dyn Source, sink: &dyn Sink) -> Result<Snapshot, BuildError> {
    snapshot_with(source, sink, default_threads())
}

/// Makes an image of `source` that takes the files [`Source::shared`] names from `shared`, whole
/// images, in place: their bytes stay in the shared images, and the new image names each by its
/// root digest, in this order. The root digest is the one a snapshot that copied the bytes has.
pub fn snapshot_shared(
    source: &dyn Source,
    shared: &[Image<'_>],
    sink: &dyn Sink,
    threads: usize,
) -> Result<Snapshot, BuildError> {
    match make(source, sink, threads, None, None, shared)? {
        Refresh::Made(s) => Ok(s),
        Refresh::Unchanged => unreachable!("a snapshot always writes"),
    }
}

/// [`refresh_hinted`] that takes the files [`Source::shared`] names from `shared`, as
/// [`snapshot_shared`] does. A file the previous image took from a shared image that the source
/// no longer names is copied.
pub fn refresh_shared(
    previous: Previous<'_, '_>,
    hint: &Hint,
    shared: &[Image<'_>],
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
) -> Result<Refresh, BuildError> {
    hinted(previous, hint, shared, source, sink, threads)
}

/// [`snapshot`] on `threads` threads. The image is the same for every number of threads.
pub fn snapshot_with(
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
) -> Result<Snapshot, BuildError> {
    match make(source, sink, threads, None, None, &[])? {
        Refresh::Made(made) => Ok(made),
        Refresh::Unchanged => unreachable!("a snapshot always writes"),
    }
}

/// The root digest an image of `source` would have, worked out without writing the image: the
/// files are read and digested as a snapshot reads them, and the bytes go nowhere. The digest of
/// a folder to compare with a kept image's, on as many threads as the machine offers.
pub fn digest(source: &dyn Source) -> Result<[u8; 32], BuildError> {
    digest_with(source, default_threads())
}

/// [`digest`] on `threads` threads. The digest is the same for every number of threads.
pub fn digest_with(source: &dyn Source, threads: usize) -> Result<[u8; 32], BuildError> {
    snapshot_with(source, &Discard, threads).map(|made| made.digest)
}

/// A sink that keeps nothing, for [`digest`].
struct Discard;

impl Sink for Discard {
    fn set_len(&self, _: u64) -> Result<(), SinkError> {
        Ok(())
    }

    fn write_at(&self, _: u64, _: &[u8]) -> Result<(), SinkError> {
        Ok(())
    }
}

/// Refreshes `previous` from `source` by walking it: a file whose size, times and inode are
/// unchanged keeps its bytes, digest and entry number, unread; every path keeps its entry number;
/// a new path takes a number never used in the line. The new image's root digest is the one a new
/// snapshot of the same folder has.
pub fn refresh(
    previous: Previous<'_, '_>,
    source: &dyn Source,
    sink: &dyn Sink,
) -> Result<Refresh, BuildError> {
    refresh_with(previous, source, sink, default_threads())
}

/// [`refresh`] on `threads` threads.
pub fn refresh_with(
    previous: Previous<'_, '_>,
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
) -> Result<Refresh, BuildError> {
    make(source, sink, threads, Some(previous), None, &[])
}

/// Refreshes `previous` with what a [`crate::journal::Journal`] said changed: only the folders
/// the hint leaves untrusted are listed from `source`, and every other folder's entries come from
/// the previous image. With [`Hint::Everything`] it is [`refresh_with`]. The image is the one a
/// walk makes, when the hint covers every change.
pub fn refresh_hinted(
    previous: Previous<'_, '_>,
    hint: &Hint,
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
) -> Result<Refresh, BuildError> {
    hinted(previous, hint, &[], source, sink, threads)
}

fn hinted(
    previous: Previous<'_, '_>,
    hint: &Hint,
    shared: &[Image<'_>],
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
) -> Result<Refresh, BuildError> {
    let Hint::Folders(dirty) = hint else {
        return make(source, sink, threads, Some(previous), None, shared);
    };
    match make(
        source,
        sink,
        threads,
        Some(previous),
        Some(&Untrusted::of(dirty)),
        shared,
    ) {
        // The source contradicts the hint: a file the journal did not report is gone or changed
        // while it was read. The journal is a hint, so the refresh starts again as a walk.
        Err(e) if contradicts_hint(&e) => {
            sink.set_len(0).map_err(BuildError::Sink)?;
            make(source, sink, threads, Some(previous), None, shared)
        }
        other => other,
    }
}

fn contradicts_hint(e: &BuildError) -> bool {
    matches!(
        e,
        BuildError::Changed { .. }
            | BuildError::Source {
                error: SourceError {
                    kind: SourceErrorKind::NotFound,
                    ..
                },
                ..
            }
    )
}

type Listing = (Vec<SourceEntry>, HashMap<Vec<u8>, Vec<u8>>);

/// Lists every folder of `source`, on `threads` threads, splitting the work by folder; symlink
/// targets are read with their folder's listing.
fn list_all(
    source: &dyn Source,
    threads: usize,
    reuse: Option<(&Image<'_>, &Untrusted)>,
) -> Result<HashMap<Vec<u8>, Listing>, BuildError> {
    struct Queue {
        todo: VecDeque<Vec<u8>>,
        busy: usize,
        failed: Option<BuildError>,
    }
    let queue = Mutex::new(Queue {
        todo: VecDeque::from([Vec::new()]),
        busy: 0,
        failed: None,
    });
    let ready = Condvar::new();
    let done: Mutex<HashMap<Vec<u8>, Listing>> = Mutex::new(HashMap::new());
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                loop {
                    let folder = {
                        let mut q = queue.lock().unwrap();
                        loop {
                            if q.failed.is_some() {
                                return;
                            }
                            if let Some(f) = q.todo.pop_front() {
                                q.busy += 1;
                                break f;
                            }
                            if q.busy == 0 {
                                return;
                            }
                            q = ready.wait(q).unwrap();
                        }
                    };
                    let kept = reuse
                        .filter(|(_, untrusted)| !untrusted.contains(&folder))
                        .and_then(|(old, _)| listing_from(old, &folder));
                    let result = match kept {
                        Some(listing) => Ok(listing),
                        None => list_one(source, &folder),
                    };
                    let mut q = queue.lock().unwrap();
                    q.busy -= 1;
                    match result {
                        Ok((entries, links)) => {
                            for e in &entries {
                                if e.kind == Some(Kind::Folder) {
                                    q.todo.push_back(join(&folder, &e.name));
                                }
                            }
                            done.lock().unwrap().insert(folder, (entries, links));
                        }
                        Err(e) => {
                            q.failed.get_or_insert(e);
                        }
                    }
                    ready.notify_all();
                }
            });
        }
    });
    let q = queue.into_inner().unwrap();
    match q.failed {
        Some(e) => Err(e),
        None => Ok(done.into_inner().unwrap()),
    }
}

/// A folder's listing as the previous image recorded it, for a folder the journal vouches for;
/// `None` when the image has no such folder, or cannot be read, so the source lists it.
fn listing_from(old: &Image<'_>, folder: &[u8]) -> Option<Listing> {
    let f = old.find(folder).ok()??;
    if f.kind() != Kind::Folder {
        return None;
    }
    let mut entries = Vec::with_capacity(f.child_count() as usize);
    let mut links = HashMap::new();
    for c in old.list(&f).ok()? {
        let c = c.ok()?;
        if c.kind() == Kind::Symlink {
            links.insert(c.name().to_vec(), old.link_target(&c).ok()?.to_vec());
        }
        entries.push(SourceEntry {
            name: c.name().to_vec(),
            kind: Some(c.kind()),
            mode: c.mode(),
            size: c.size(),
            modified: c.modified(),
            changed: c.changed(),
            inode: c.host_inode(),
        });
    }
    Some((entries, links))
}

fn list_one(source: &dyn Source, folder: &[u8]) -> Result<Listing, BuildError> {
    let mut entries = source.list(folder).map_err(|error| BuildError::Source {
        path: folder.to_vec(),
        error,
    })?;
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut links = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        if !valid_name(&e.name) || (i > 0 && entries[i - 1].name == e.name) {
            return Err(BuildError::BadName {
                folder: folder.to_vec(),
                name: e.name.clone(),
            });
        }
        if e.kind == Some(Kind::Symlink) {
            let path = join(folder, &e.name);
            let target = source
                .read_link(&path)
                .map_err(|error| BuildError::Source {
                    path: path.clone(),
                    error,
                })?;
            links.insert(e.name.clone(), target);
        }
    }
    Ok((entries, links))
}

fn symlink_digest(target: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"poet-vm-symlink-1\0");
    h.update(target);
    h.finalize().into()
}

/// A node's digest: of its kind alone, since it holds no data; its mode is in its folder's.
fn node_digest(kind: Kind) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"poet-vm-node-1\0");
    h.update([kind.to_byte()]);
    h.finalize().into()
}

fn make(
    source: &dyn Source,
    sink: &dyn Sink,
    threads: usize,
    previous: Option<Previous<'_, '_>>,
    untrusted: Option<&Untrusted>,
    shared: &[Image<'_>],
) -> Result<Refresh, BuildError> {
    if shared.len() > MAX_SHARED {
        return Err(BuildError::SharedNotWhole { index: MAX_SHARED });
    }
    if let Some(index) = shared
        .iter()
        .position(|i| i.base().is_some() || i.shared_count() != 0)
    {
        return Err(BuildError::SharedNotWhole { index });
    }
    let reuse = previous.zip(untrusted).map(|(p, u)| (p.image, u));
    let mut listings = list_all(source, threads, reuse)?;

    // The rows: breadth first, each folder's entries together and sorted by name.
    let mut nodes: Vec<Node> = vec![Node {
        path: Vec::new(),
        kind: Kind::Folder,
        mode: 0o755,
        size: 0,
        modified: (0, 0),
        inode: 0,
        changed: (0, 0),
        parent: 0,
        first: 0,
        count: 0,
        number: 0,
        work: Work::Read,
        data: 0,
        digest: [0; 32],
    }];
    let mut targets: HashMap<u32, Vec<u8>> = HashMap::new();
    let mut skipped = Vec::new();
    let mut row = 0usize;
    while row < nodes.len() {
        if nodes[row].kind == Kind::Folder {
            let (entries, mut links) = listings.remove(&nodes[row].path).unwrap_or_default();
            let first = u32::try_from(nodes.len()).map_err(|_| BuildError::TooLarge)?;
            let mut count = 0u32;
            for e in entries {
                let path = join(&nodes[row].path, &e.name);
                let Some(kind) = e.kind else {
                    skipped.push(path);
                    continue;
                };
                let mut size = if kind == Kind::Folder || kind.is_node() {
                    0
                } else {
                    e.size
                };
                if kind == Kind::Symlink {
                    let target = links.remove(&e.name).unwrap_or_default();
                    size = target.len() as u64;
                    targets.insert(nodes.len() as u32, target);
                }
                nodes.push(Node {
                    path,
                    kind,
                    // A symlink's mode means nothing and differs by system; one format on
                    // every host stores 0777, as Linux reports.
                    mode: if kind == Kind::Symlink {
                        0o777
                    } else {
                        e.mode & 0o7777
                    },
                    size,
                    modified: e.modified,
                    inode: e.inode,
                    changed: e.changed,
                    parent: row as u32,
                    first: 0,
                    count: 0,
                    number: 0,
                    work: Work::Read,
                    data: 0,
                    digest: [0; 32],
                });
                count += 1;
            }
            nodes[row].first = if count == 0 { 0 } else { first };
            nodes[row].count = count;
        }
        row += 1;
    }
    if nodes.len() as u64 > u64::from(MAX_NUMBERS) {
        return Err(BuildError::TooLarge);
    }
    skipped.sort();

    // Files the source shows as files of a shared image: their digest and place come from it,
    // unread.
    if !shared.is_empty() {
        for n in nodes.iter_mut().filter(|n| n.kind == Kind::File) {
            let Some(r) = source.shared(&n.path) else {
                continue;
            };
            let mismatch = || BuildError::SharedMismatch {
                path: n.path.clone(),
            };
            let image = shared.get(usize::from(r.image)).ok_or_else(mismatch)?;
            let e = image.entry(r.number).map_err(|_| mismatch())?;
            if e.kind() != Kind::File || e.size() != n.size {
                return Err(mismatch());
            }
            let (holder, _, _) = image.data_range(&e).ok_or_else(mismatch)?;
            if holder != Holder::Image {
                return Err(mismatch());
            }
            n.digest = e.digest();
            n.work = Work::InShared(r.image, crate::format::u64_at(e.raw(), E_DATA));
        }
    }

    // Entry numbers, and what each file's bytes need.
    let mut number_space = nodes.len() as u64;
    let mut dirty = previous.is_none();
    let mut base: Option<(&Image<'_>, [u8; 32], u64)> = None;
    if let Some(prev) = previous {
        let old = prev.image;
        let mut next = u64::from(old.number_space());
        dirty |= nodes.len() as u32 != old.len();
        // Another list of shared images is another table, so the image is written again.
        dirty |= usize::from(old.shared_count()) != shared.len()
            || shared
                .iter()
                .enumerate()
                .any(|(k, i)| old.shared_digest(k as u16) != Some(i.digest()));
        let racy_from = prev.written.0 - RACY_SECONDS;
        for n in nodes.iter_mut() {
            let found = old
                .find(&n.path)
                .map_err(|_| BuildError::PreviousDamaged)?
                .filter(|e| e.kind() == n.kind);
            let Some(e) = found else {
                n.number = u32::try_from(next).map_err(|_| BuildError::TooLarge)?;
                next += 1;
                dirty = true;
                continue;
            };
            n.number = e.number();
            let same_stat = e.mode() == n.mode
                && e.modified() == n.modified
                && e.host_inode() == n.inode
                && e.changed() == n.changed;
            dirty |= !same_stat;
            if let Work::InShared(k, off) = n.work {
                dirty |= e.digest() != n.digest
                    || e.holder() != Holder::Shared(k)
                    || crate::format::u64_at(e.raw(), E_DATA) != off;
                continue;
            }
            if n.kind == Kind::File {
                let same = same_stat && e.size() == n.size;
                // A racy file is read again: it is unchanged when its bytes give the previous
                // digest (ADR k7qa).
                let trusted =
                    same && (n.modified.0 < racy_from || digest_of(source, n)? == e.digest());
                if trusted {
                    n.digest = e.digest();
                    n.work = Work::Copy(e.number());
                } else {
                    dirty = true;
                }
            }
        }
        if next > u64::from(MAX_NUMBERS) {
            return Err(BuildError::TooLarge);
        }
        number_space = next;
        // Symlinks are compared by their targets, read with the listing.
        for (&r, target) in &targets {
            let n = &nodes[r as usize];
            match old.find(&n.path).ok().flatten() {
                Some(e) if e.kind() == Kind::Symlink && e.digest() == symlink_digest(target) => {}
                _ => dirty = true,
            }
        }
        if !dirty {
            return Ok(Refresh::Unchanged);
        }
        // Where kept bytes live: in the line's base, which is the previous image's base, or the
        // previous image itself when it has none. Bytes the previous image held itself, over a
        // base, are copied.
        let (base_image, base_digest, base_len, prev_is_base) = match old.base() {
            Some(d) => (old, d, old_base_len(old), false),
            None => (old, old.digest(), old.layout().data_len, true),
        };
        let mut own = 0u64;
        let mut base_live = 0u64;
        for n in nodes.iter_mut() {
            if n.kind != Kind::File {
                if n.kind == Kind::Symlink {
                    own += n.size;
                }
                continue;
            }
            match n.work {
                Work::Copy(number) => {
                    let e = old.entry(number).map_err(|_| BuildError::PreviousDamaged)?;
                    let (holder, _, _) = old.data_range(&e).expect("a file has data");
                    // Bytes the previous image took from a shared image the source no longer
                    // names are copied.
                    let in_base =
                        (prev_is_base && holder == Holder::Image) || holder == Holder::Base;
                    if in_base {
                        let off = crate::format::u64_at(e.raw(), E_DATA);
                        n.work = Work::InBase(off);
                        base_live += n.size;
                    } else {
                        own += n.size;
                    }
                }
                Work::InShared(..) => {}
                _ => own += n.size,
            }
        }
        // Merge into a whole image when the line's own bytes pass a quarter of what it holds, or
        // when the base holds more dead bytes than live ones.
        let merge =
            own.saturating_mul(4) > own + base_live || base_live.saturating_mul(2) < base_len;
        if merge {
            for n in nodes.iter_mut() {
                if let Work::InBase(_) = n.work {
                    let e = old.find(&n.path).ok().flatten().expect("found above");
                    n.work = Work::Copy(e.number());
                }
            }
        } else {
            base = Some((base_image, base_digest, base_len));
        }
    } else {
        for (r, n) in nodes.iter_mut().enumerate() {
            n.number = r as u32;
        }
    }

    // The data region: files of a page or more start on a page, and the next file starts on a
    // 4 KiB boundary after one, so the rest of its last 4 KiB is zero (ADR k7qa). Bytes left in
    // the base take no room here.
    let mut data_len = 0u64;
    let mut paths_len = 0u64;
    for n in nodes.iter_mut() {
        paths_len += n.path.len() as u64;
        if n.kind == Kind::Folder || n.kind.is_node() {
            continue;
        }
        if let Work::InBase(off) | Work::InShared(_, off) = n.work {
            n.data = off;
            continue;
        }
        if n.size >= PAGE {
            data_len = data_len.div_ceil(PAGE) * PAGE;
        }
        n.data = data_len;
        data_len = data_len.checked_add(n.size).ok_or(BuildError::TooLarge)?;
        if n.size >= PAGE {
            data_len = data_len.div_ceil(LINUX_PAGE) * LINUX_PAGE;
        }
    }
    if paths_len > u64::from(u32::MAX) {
        return Err(BuildError::TooLarge);
    }
    let count = nodes.len() as u64;
    let slots = slots_for(count).ok_or(BuildError::TooLarge)?;
    let layout = Layout::new(
        count,
        number_space,
        paths_len,
        slots,
        data_len,
        shared.len() as u64,
    )
    .ok_or(BuildError::TooLarge)?;
    sink.set_len(layout.total).map_err(BuildError::Sink)?;

    // File contents, on several threads, by chunks of files: read from the source, or copied
    // from the previous image.
    let files: Vec<u32> = (0..nodes.len() as u32)
        .filter(|&r| {
            let n = &nodes[r as usize];
            n.kind == Kind::File && !matches!(n.work, Work::InBase(_) | Work::InShared(..))
        })
        .collect();
    let old = previous.map(|p| p.image);
    let next = AtomicUsize::new(0);
    let digests: Mutex<Vec<(u32, [u8; 32])>> = Mutex::new(Vec::with_capacity(files.len()));
    let failed: Mutex<Option<BuildError>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..threads.max(1) {
            scope.spawn(|| {
                let mut buf = vec![0u8; READ_BUF];
                let mut mine = Vec::new();
                loop {
                    if failed.lock().unwrap().is_some() {
                        return;
                    }
                    let start = next.fetch_add(CHUNK, Ordering::Relaxed);
                    if start >= files.len() {
                        break;
                    }
                    for &r in &files[start..(start + CHUNK).min(files.len())] {
                        let n = &nodes[r as usize];
                        let result = match (n.work, old) {
                            (Work::Copy(number), Some(old)) => {
                                copy_kept(old, number, sink, n, layout.data_off).map(|()| None)
                            }
                            _ => copy_file(source, sink, n, layout.data_off, &mut buf).map(Some),
                        };
                        match result {
                            Ok(Some(d)) => mine.push((r, d)),
                            Ok(None) => {}
                            Err(e) => {
                                failed.lock().unwrap().get_or_insert(e);
                                return;
                            }
                        }
                    }
                }
                digests.lock().unwrap().extend(mine);
            });
        }
    });
    if let Some(e) = failed.into_inner().unwrap() {
        return Err(e);
    }
    let files_read = digests.lock().unwrap().len() as u64;
    let files_kept = nodes
        .iter()
        .filter(|n| n.kind == Kind::File && matches!(n.work, Work::InBase(_) | Work::Copy(_)))
        .count() as u64;
    let files_shared = nodes
        .iter()
        .filter(|n| matches!(n.work, Work::InShared(..)))
        .count() as u64;
    for (r, d) in digests.into_inner().unwrap() {
        nodes[r as usize].digest = d;
    }
    for (&r, target) in &targets {
        let n = &mut nodes[r as usize];
        sink.write_at(layout.data_off + n.data, target)
            .map_err(BuildError::Sink)?;
        n.digest = symlink_digest(target);
    }
    for n in nodes.iter_mut().filter(|n| n.kind.is_node()) {
        n.digest = node_digest(n.kind);
    }

    // The Merkle tree, from the leaves up: a folder's entries come after it.
    for r in (0..nodes.len()).rev() {
        if nodes[r].kind != Kind::Folder {
            continue;
        }
        let mut h = Sha256::new();
        h.update(b"poet-vm-folder-1\0");
        let (first, count) = (nodes[r].first as usize, nodes[r].count as usize);
        for c in &nodes[first..first + count] {
            let name = match c.path.iter().rposition(|&b| b == b'/') {
                Some(i) => &c.path[i + 1..],
                None => &c.path[..],
            };
            h.update([c.kind.to_byte()]);
            h.update(c.mode.to_le_bytes());
            h.update((name.len() as u32).to_le_bytes());
            h.update(name);
            h.update(c.digest);
        }
        nodes[r].digest = h.finalize().into();
    }
    let root = nodes[0].digest;
    let key = index_key(&root);

    // Everything before the data region, in one write.
    let mut head = vec![0u8; layout.data_off as usize];
    head[..8].copy_from_slice(&MAGIC);
    put32(&mut head, H_VERSION, VERSION);
    put32(&mut head, H_COUNT, count as u32);
    put32(&mut head, H_NUMBERS, number_space as u32);
    put64(&mut head, H_PATHS_LEN, paths_len);
    put64(&mut head, H_SLOTS, slots);
    put64(&mut head, H_DATA_LEN, data_len);
    head[H_ROOT..H_ROOT + 32].copy_from_slice(&root);
    head[H_KEY..H_KEY + 16].copy_from_slice(&key);
    if let Some((_, digest, len)) = base {
        head[H_BASE..H_BASE + 32].copy_from_slice(&digest);
        put64(&mut head, H_BASE_DATA, len);
    }
    put32(&mut head, H_SHARED, shared.len() as u32);
    for (k, image) in shared.iter().enumerate() {
        let row = (layout.shared_off + k as u64 * SHARED_LEN) as usize;
        head[row..row + 32].copy_from_slice(&image.digest());
        put64(&mut head, row + 32, image.layout().data_len);
    }
    for n in 0..number_space {
        put32(&mut head, (layout.numbers_off + n * 4) as usize, NO_ROW);
    }
    let mut path_off = 0u64;
    let mask = slots - 1;
    let mut index = vec![EMPTY_SLOT; slots as usize];
    for (r, n) in nodes.iter().enumerate() {
        let e = (layout.entries_off + r as u64 * ENTRY_LEN) as usize;
        put32(&mut head, e + E_NUMBER, n.number);
        head[e + E_KIND] = n.kind.to_byte();
        match n.work {
            Work::InBase(_) => head[e + E_FLAGS] = FLAG_IN_BASE,
            Work::InShared(k, _) => {
                head[e + E_FLAGS] = FLAG_IN_SHARED;
                head[e + E_SHARED..e + E_SHARED + 2].copy_from_slice(&k.to_le_bytes());
            }
            _ => {}
        }
        put32(&mut head, e + E_MODE, n.mode);
        put32(&mut head, e + E_PARENT, n.parent);
        put32(&mut head, e + E_FIRST, n.first);
        put32(&mut head, e + E_COUNT, n.count);
        put32(&mut head, e + E_PATH_OFF, path_off as u32);
        put32(&mut head, e + E_PATH_LEN, n.path.len() as u32);
        put64(&mut head, e + E_SIZE, n.size);
        put64(&mut head, e + E_DATA, n.data);
        put64(&mut head, e + E_MTIME_S, n.modified.0 as u64);
        put32(&mut head, e + E_MTIME_NS, n.modified.1);
        let d = (layout.digests_off + r as u64 * DIGEST_LEN) as usize;
        head[d..d + 32].copy_from_slice(&n.digest);
        let st = (layout.stats_off + r as u64 * STAT_LEN) as usize;
        put64(&mut head, st, n.inode);
        put64(&mut head, st + 8, n.changed.0 as u64);
        put32(&mut head, st + 16, n.changed.1);
        put32(
            &mut head,
            (layout.numbers_off + u64::from(n.number) * 4) as usize,
            r as u32,
        );
        let p = (layout.paths_off + path_off) as usize;
        head[p..p + n.path.len()].copy_from_slice(&n.path);
        path_off += n.path.len() as u64;
        // A used slot is never all ones: no entry has the number u32::MAX.
        let hash = sip::hash(&key, &[&n.path]);
        let mut at = (hash & mask) as usize;
        while index[at] != EMPTY_SLOT {
            at = (at + 1) & mask as usize;
        }
        index[at] = (hash >> 32) << 32 | u64::from(n.number);
    }
    for (at, slot) in index.iter().enumerate() {
        put64(
            &mut head,
            layout.index_off as usize + at * SLOT_LEN as usize,
            *slot,
        );
    }
    sink.write_at(0, &head).map_err(BuildError::Sink)?;
    Ok(Refresh::Made(Snapshot {
        digest: root,
        entries: count as u32,
        len: layout.total,
        skipped,
        base: base.map(|(_, d, _)| d),
        files_read,
        files_kept,
        files_shared,
    }))
}

fn old_base_len(old: &Image<'_>) -> u64 {
    old.base_data_len()
}

/// Copies a kept file's bytes from the previous image, where they were already checked.
fn copy_kept(
    old: &Image<'_>,
    number: Number,
    sink: &dyn Sink,
    n: &Node,
    data_off: u64,
) -> Result<(), BuildError> {
    let e = old.entry(number).map_err(|_| BuildError::PreviousDamaged)?;
    let bytes = old.content(&e).map_err(|_| BuildError::PreviousDamaged)?;
    sink.write_at(data_off + n.data, bytes)
        .map_err(BuildError::Sink)
}

/// The key of an image's path index: 128 bits of the SHA-256 of its root digest (ADR k7qa,
/// decision 2), so the same folder gives the same image.
pub fn index_key(root: &[u8; 32]) -> [u8; 16] {
    let mut h = Sha256::new();
    h.update(b"poet-vm-index-key-1\0");
    h.update(root);
    let d: [u8; 32] = h.finalize().into();
    let mut key = [0u8; 16];
    key.copy_from_slice(&d[..16]);
    key
}

fn copy_file(
    source: &dyn Source,
    sink: &dyn Sink,
    n: &Node,
    data_off: u64,
    buf: &mut [u8],
) -> Result<[u8; 32], BuildError> {
    let mut h = Sha256::new();
    let mut at = 0u64;
    let fail = |error| BuildError::Source {
        path: n.path.clone(),
        error,
    };
    let mut file = source.open(&n.path).map_err(fail)?;
    while at < n.size {
        let want = ((n.size - at) as usize).min(buf.len());
        let got = file.read(&mut buf[..want]).map_err(fail)?.min(want);
        if got == 0 {
            return Err(BuildError::Changed {
                path: n.path.clone(),
            });
        }
        sink.write_at(data_off + n.data + at, &buf[..got])
            .map_err(BuildError::Sink)?;
        h.update(&buf[..got]);
        at += got as u64;
    }
    // The file must end where its listing said.
    let mut one = [0u8; 1];
    if file.read(&mut one).map_err(fail)? != 0 {
        return Err(BuildError::Changed {
            path: n.path.clone(),
        });
    }
    Ok(h.finalize().into())
}

/// The SHA-256 of a file's bytes, read from the source, which must be the size its listing said.
fn digest_of(source: &dyn Source, n: &Node) -> Result<[u8; 32], BuildError> {
    let mut h = Sha256::new();
    let fail = |error| BuildError::Source {
        path: n.path.clone(),
        error,
    };
    let mut file = source.open(&n.path).map_err(fail)?;
    let mut buf = [0u8; 16 * 1024];
    let mut at = 0u64;
    loop {
        let got = file.read(&mut buf).map_err(fail)?;
        if got == 0 {
            break;
        }
        at += got as u64;
        if at > n.size {
            return Err(BuildError::Changed {
                path: n.path.clone(),
            });
        }
        h.update(&buf[..got]);
    }
    if at != n.size {
        return Err(BuildError::Changed {
            path: n.path.clone(),
        });
    }
    Ok(h.finalize().into())
}

fn put32(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(b: &mut [u8], at: usize, v: u64) {
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}
