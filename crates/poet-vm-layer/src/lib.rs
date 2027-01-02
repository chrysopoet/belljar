//! `poet-vm-layer` on the machine: [`FileSink`] writes an image file, [`snapshot`] makes one atomically, [`MappedImage`] maps an image file (with its base) and
//! checks it once before anything reads it, [`Line`] keeps the images of one folder over time,
//! refreshed by walk, [`LayerFile`] keeps a layer in its file and forks a kept one
//! ([`LayerFile::fork`]), [`LayerTree`] keeps a folder of layers as a tree, and [`ExtentFile`]
//! writes and checks a file of named extents.

#![warn(missing_docs)]

mod extent_file;
mod layer_file;
mod line;
mod tree;
pub mod walk;
pub use extent_file::{ExtentFile, ExtentFileError};
pub use layer_file::{
    LayerFile, LayerFileError, MappedLayer, Pages, Recording, Sharing, read_layer_file, resume_kept,
};
pub use line::{Cut, Line, Refreshed};
pub use tree::{LayerTree, LayerTreeError};
pub use walk::{DirSource, source_error};

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use poet_vm_image::Image;
use poet_vm_image::build::{
    self, BuildError, Sink, SinkError, SinkErrorKind, Snapshot, Source, SourceErrorKind,
};

/// Why a `poet-vm-layer` operation on the machine failed.
#[derive(Debug)]
pub enum FsError {
    /// Making the image failed.
    Build(BuildError),
    /// The image file is not a poet-vm image, or is damaged.
    Image(poet_vm_image::Error),
    /// The image file could not be opened, written, renamed or mapped.
    Io {
        /// The file.
        path: PathBuf,
        /// What a caller can act on.
        kind: SourceErrorKind,
        /// The system's words, for a person.
        detail: String,
    },
}

impl std::fmt::Display for FsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FsError::Build(e) => e.fmt(f),
            FsError::Image(e) => e.fmt(f),
            FsError::Io { path, detail, .. } => write!(f, "{}: {detail}", path.display()),
        }
    }
}

impl std::error::Error for FsError {}

fn kind_of(e: &io::Error) -> SourceErrorKind {
    match e.kind() {
        io::ErrorKind::NotFound => SourceErrorKind::NotFound,
        io::ErrorKind::PermissionDenied => SourceErrorKind::Denied,
        _ => SourceErrorKind::Io,
    }
}

fn sink_error(e: io::Error) -> SinkError {
    SinkError {
        kind: if e.kind() == io::ErrorKind::StorageFull {
            SinkErrorKind::Full
        } else {
            SinkErrorKind::Io
        },
        detail: e.to_string(),
    }
}

fn io_error(path: &Path, e: io::Error) -> FsError {
    FsError::Io {
        path: path.to_path_buf(),
        kind: kind_of(&e),
        detail: e.to_string(),
    }
}

/// An image file being written, by offset, from several threads.
pub struct FileSink {
    file: File,
}

impl FileSink {
    /// Writes into `file`, which is open for writing.
    pub fn new(file: File) -> FileSink {
        FileSink { file }
    }
}

impl Sink for FileSink {
    fn set_len(&self, len: u64) -> Result<(), SinkError> {
        self.file.set_len(len).map_err(sink_error)
    }

    fn write_at(&self, offset: u64, bytes: &[u8]) -> Result<(), SinkError> {
        os::write_all_at(&self.file, bytes, offset).map_err(sink_error)
    }
}

/// Makes an image of `source` at `image`, atomically: it is written beside `image` under another
/// name, synced, and renamed into place, so `image` is either the old file or the whole new one.
pub fn snapshot(source: &dyn Source, image: &Path) -> Result<Snapshot, FsError> {
    snapshot_with(source, image, build::default_threads())
}

/// [`snapshot`] on `threads` threads; the image is the same for every number.
pub fn snapshot_with(
    source: &dyn Source,
    image: &Path,
    threads: usize,
) -> Result<Snapshot, FsError> {
    publish_snapshot(image, |sink| build::snapshot_with(source, sink, threads))
}

/// [`snapshot_with`] that takes the files [`Source::shared`] names from `shared`, in place
/// ([`build::snapshot_shared`]): the image at `image` holds their tables, not their bytes.
pub fn snapshot_shared(
    source: &dyn Source,
    shared: &[Image<'_>],
    image: &Path,
    threads: usize,
) -> Result<Snapshot, FsError> {
    publish_snapshot(image, |sink| {
        build::snapshot_shared(source, shared, sink, threads)
    })
}

/// Only the writer that created the staging file may publish or remove it.
fn publish_snapshot(
    image: &Path,
    build: impl FnOnce(&FileSink) -> Result<Snapshot, BuildError>,
) -> Result<Snapshot, FsError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let temp = image.with_file_name(format!(".poet-vm-{}-{id}.partial", std::process::id()));
    let file = File::create_new(&temp).map_err(|e| io_error(&temp, e))?;
    let sink = FileSink::new(file);
    match build(&sink) {
        Ok(snapshot) => {
            finish(sink, &temp, image)?;
            Ok(snapshot)
        }
        Err(error) => {
            drop(sink);
            let _ = fs::remove_file(temp);
            Err(FsError::Build(error))
        }
    }
}

/// Writes through a [`FileSink`] on `temp`, syncs it and renames it to `to`; on any failure the
/// temporary file is removed and `to` is untouched.
pub(crate) fn write_atomically<T>(
    temp: &Path,
    to: &Path,
    write: impl FnOnce(&FileSink) -> Result<T, BuildError>,
) -> Result<T, FsError> {
    let (made, sink) = write_unsynced(temp, write)?;
    finish(sink, temp, to)?;
    Ok(made)
}

/// Writes through a [`FileSink`] on `temp`, and gives the sink back unsynced; on a failure the
/// temporary file is removed.
pub(crate) fn write_unsynced<T>(
    temp: &Path,
    write: impl FnOnce(&FileSink) -> Result<T, BuildError>,
) -> Result<(T, FileSink), FsError> {
    let file = File::create(temp).map_err(|e| io_error(temp, e))?;
    let sink = FileSink::new(file);
    match write(&sink) {
        Ok(made) => Ok((made, sink)),
        Err(e) => {
            drop(sink);
            let _ = fs::remove_file(temp);
            Err(FsError::Build(e))
        }
    }
}

/// Syncs a written file in order and renames it to `to`; on a failure it is removed.
pub(crate) fn finish(sink: FileSink, temp: &Path, to: &Path) -> Result<(), FsError> {
    let done = sync_ordered(&sink.file).and_then(|()| {
        if temp == to {
            Ok(())
        } else {
            fs::rename(temp, to)
        }
    });
    drop(sink);
    if let Err(e) = done {
        let _ = fs::remove_file(temp);
        return Err(io_error(to, e));
    }
    Ok(())
}

/// Orders a file's writes before every later write to the disk, such as the rename that puts it
/// in place, without forcing them out (ADR k7qa): `F_BARRIERFSYNC` on macOS, and
/// `sync_data` elsewhere. A crash leaves the file whole or the rename undone; a power loss may lose
/// both. Where the file system refuses the barrier, the file is synced in full.
pub(crate) fn sync_ordered(file: &File) -> io::Result<()> {
    os::sync_ordered(file)
}

/// An image file mapped read-only, with the base image it keeps data in if it has one, and
/// checked in full once, when it is opened: a damaged image is refused here, before any reader
/// sees it. On Windows a mapped file cannot be deleted as a folder's contents are: drop the mapping
/// before removing the folder that holds it.
pub struct MappedImage {
    map: memmap2::Mmap,
    base: Option<memmap2::Mmap>,
    shared: Vec<memmap2::Mmap>,
}

fn map_file(path: &Path) -> Result<memmap2::Mmap, FsError> {
    let file = File::open(path).map_err(|e| io_error(path, e))?;
    // SAFETY: the mapping is read-only, and images are never written in place: a new image is a
    // new file renamed into place, so the mapped file does not change under the mapping.
    unsafe { memmap2::Mmap::map(&file) }.map_err(|e| io_error(path, e))
}

impl MappedImage {
    /// Maps and checks the image at `path`, which keeps no data in a base.
    pub fn open(path: &Path) -> Result<MappedImage, FsError> {
        let mapped = MappedImage::open_unchecked(path)?;
        mapped.image().verify().map_err(FsError::Image)?;
        Ok(mapped)
    }

    /// Maps and checks the image at `path`, whose unchanged files' data is in the image at
    /// `base`. An image with no base opens here too, and leaves `base` unmapped.
    pub fn open_on(path: &Path, base: &Path) -> Result<MappedImage, FsError> {
        let mapped = MappedImage::open_on_unchecked(path, base)?;
        mapped.image().verify().map_err(FsError::Image)?;
        Ok(mapped)
    }

    /// Maps the image at `path`, and checks only its header and the bounds of its tables, in time
    /// that does not grow with the image. For an image this process wrote or already checked;
    /// every read is still bounds-checked, so damage is an error, never a crash.
    pub fn open_unchecked(path: &Path) -> Result<MappedImage, FsError> {
        let map = map_file(path)?;
        let layout = Image::open(&map).map_err(FsError::Image)?.layout();
        read_ahead(&map, layout);
        Ok(MappedImage {
            map,
            base: None,
            shared: Vec::new(),
        })
    }

    /// [`MappedImage::open_on`] with the checks of [`MappedImage::open_unchecked`].
    pub fn open_on_unchecked(path: &Path, base: &Path) -> Result<MappedImage, FsError> {
        let map = map_file(path)?;
        let needs = match Image::open(&map) {
            Ok(image) => {
                read_ahead(&map, image.layout());
                return Ok(MappedImage {
                    map,
                    base: None,
                    shared: Vec::new(),
                });
            }
            Err(poet_vm_image::Error::NeedsBase { .. }) => true,
            Err(e) => return Err(FsError::Image(e)),
        };
        debug_assert!(needs);
        let base = map_file(base)?;
        {
            let base_image = Image::open(&base).map_err(FsError::Image)?;
            let image = Image::open_on(&map, &base_image).map_err(FsError::Image)?;
            read_ahead(&map, image.layout());
        }
        Ok(MappedImage {
            map,
            base: Some(base),
            shared: Vec::new(),
        })
    }

    /// Maps and checks the image at `path` with the base at `base`, if it names one, and the
    /// shared images at `shared`, in the order it names them ([`Image::open_with`]). Each shared
    /// image is mapped and checked as well. A base or a shared image that is not the named one
    /// is refused, as [`Image::open_with`] refuses it.
    pub fn open_with(
        path: &Path,
        base: Option<&Path>,
        shared: &[&Path],
    ) -> Result<MappedImage, FsError> {
        let mapped = MappedImage::open_with_unchecked(path, base, shared)?;
        for map in [&mapped.base].into_iter().flatten().chain(&mapped.shared) {
            Image::open_tables(map)
                .and_then(|i| i.verify())
                .map_err(FsError::Image)?;
        }
        mapped.image().verify().map_err(FsError::Image)?;
        Ok(mapped)
    }

    /// [`MappedImage::open_with`] with the checks of [`MappedImage::open_unchecked`].
    pub fn open_with_unchecked(
        path: &Path,
        base: Option<&Path>,
        shared: &[&Path],
    ) -> Result<MappedImage, FsError> {
        let map = map_file(path)?;
        let base = base.map(map_file).transpose()?;
        let shared = shared
            .iter()
            .map(|p| map_file(p))
            .collect::<Result<Vec<_>, _>>()?;
        let mapped = MappedImage { map, base, shared };
        let layout = mapped.try_image().map_err(FsError::Image)?.layout();
        read_ahead(&mapped.map, layout);
        Ok(mapped)
    }

    fn try_image(&self) -> Result<Image<'_>, poet_vm_image::Error> {
        let base = self.base.as_deref().map(Image::open_tables).transpose()?;
        let shared = self
            .shared
            .iter()
            .map(|m| Image::open_tables(m))
            .collect::<Result<Vec<_>, _>>()?;
        Image::open_with(&self.map, base.as_ref(), &shared)
    }

    /// The image, read in place from the mapping.
    pub fn image(&self) -> Image<'_> {
        // Opening checked the header, the base and the shared images, so this cannot fail.
        self.try_image().expect("checked when mapped")
    }

    /// The mapped bytes of the image itself, without its base.
    pub fn bytes(&self) -> &[u8] {
        &self.map
    }
}

/// Asks the system to read ahead the tables every reader uses (entries, numbers, paths, the path
/// index), so a cold read waits for them less; the digests and the data are read on demand. Advice
/// only: a refusal changes nothing. memmap2 offers it on Unix only, so Windows reads on demand.
#[cfg(unix)]
fn read_ahead(map: &memmap2::Mmap, layout: poet_vm_image::Layout) {
    for (start, end) in [(0, layout.digests_off), (layout.paths_off, layout.data_off)] {
        let _ = map.advise_range(
            memmap2::Advice::WillNeed,
            start as usize,
            (end - start) as usize,
        );
    }
}

#[cfg(not(unix))]
fn read_ahead(_map: &memmap2::Mmap, _layout: poet_vm_image::Layout) {}

#[cfg(unix)]
mod os {
    use super::*;
    use std::os::unix::fs::FileExt;

    pub fn write_all_at(f: &File, b: &[u8], off: u64) -> io::Result<()> {
        f.write_all_at(b, off)
    }

    pub fn read_exact_at(f: &File, b: &mut [u8], off: u64) -> io::Result<()> {
        f.read_exact_at(b, off)
    }

    #[cfg(target_os = "macos")]
    pub fn sync_ordered(f: &File) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        const F_BARRIERFSYNC: i32 = 85;
        unsafe extern "C" {
            fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        }
        // SAFETY: a plain call on a descriptor the caller owns, with no pointer.
        if unsafe { fcntl(f.as_raw_fd(), F_BARRIERFSYNC) } == 0 {
            return Ok(());
        }
        f.sync_all()
    }

    #[cfg(not(target_os = "macos"))]
    pub fn sync_ordered(f: &File) -> io::Result<()> {
        f.sync_data()
    }

    /// Makes `to`, which does not exist, a copy-on-write clone of `from`: the two share every
    /// block until one is written (ADR 37g4).
    #[cfg(target_os = "macos")]
    pub fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| {
            std::ffi::CString::new(p.as_os_str().as_bytes())
                .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
        };
        let (from, to) = (c(from)?, c(to)?);
        // SAFETY: two valid C strings, alive for the call.
        if unsafe { libc::clonefile(from.as_ptr(), to.as_ptr(), 0) } == 0 {
            return Ok(());
        }
        Err(io::Error::last_os_error())
    }

    /// Makes `to`, which does not exist, a copy-on-write clone of `from` (ADR 37g4), on a file
    /// system that offers it (btrfs, XFS).
    #[cfg(target_os = "linux")]
    pub fn clone_file(from: &Path, to: &Path) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let source = File::open(from)?;
        let target = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(to)?;
        // SAFETY: two descriptors this function owns, and no pointer.
        if unsafe { libc::ioctl(target.as_raw_fd(), libc::FICLONE, source.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        drop(target);
        let _ = std::fs::remove_file(to);
        Err(e)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub fn clone_file(_from: &Path, _to: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::os::windows::fs::FileExt;

    pub fn write_all_at(f: &File, mut b: &[u8], mut off: u64) -> io::Result<()> {
        while !b.is_empty() {
            let n = f.seek_write(b, off)?;
            if n == 0 {
                return Err(io::ErrorKind::WriteZero.into());
            }
            b = &b[n..];
            off += n as u64;
        }
        Ok(())
    }

    pub fn sync_ordered(f: &File) -> io::Result<()> {
        f.sync_data()
    }

    /// Windows offers block cloning on ReFS only, through a call this crate does not make, so a
    /// fork copies (ADR 37g4).
    pub fn clone_file(_from: &Path, _to: &Path) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn read_exact_at(f: &File, mut b: &mut [u8], mut off: u64) -> io::Result<()> {
        while !b.is_empty() {
            let n = f.seek_read(b, off)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            b = &mut b[n..];
            off += n as u64;
        }
        Ok(())
    }
}
