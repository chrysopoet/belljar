//! carboy's walk of a folder on the machine (ADR k7qa). [`DirSource`] is
//! the [`Source`] of a snapshot and of a refresh by walk. It lists a folder with the system's bulk
//! call where there is one, `getattrlistbulk` on macOS, which gives every entry's name, kind,
//! mode, size, times and inode in a few calls, and with `read_dir` and one `lstat` for each entry
//! elsewhere. Symlinks are kept as symlinks and never followed; what is not a file, a folder or a
//! symlink is listed with no kind, and left out of an image.

#![warn(missing_docs)]

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use belljar_image::Kind;
use belljar_image::build::{Source, SourceEntry, SourceError, SourceErrorKind, SourceFile};

#[cfg(target_os = "macos")]
mod bulk;

/// A folder on the machine as the [`Source`] of a snapshot or a refresh.
pub struct DirSource {
    root: PathBuf,
}

impl DirSource {
    /// The folder at `root`.
    pub fn new(root: impl Into<PathBuf>) -> DirSource {
        DirSource { root: root.into() }
    }

    fn path(&self, rel: &[u8]) -> Result<PathBuf, SourceError> {
        if rel.is_empty() {
            return Ok(self.root.clone());
        }
        Ok(self.root.join(os::from_bytes(rel)?))
    }
}

/// The kind a caller can act on, for a system error.
pub fn source_error(e: io::Error) -> SourceError {
    SourceError {
        kind: match e.kind() {
            io::ErrorKind::NotFound => SourceErrorKind::NotFound,
            io::ErrorKind::PermissionDenied => SourceErrorKind::Denied,
            _ => SourceErrorKind::Io,
        },
        detail: e.to_string(),
    }
}

struct HostFile(File);

impl SourceFile for HostFile {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, SourceError> {
        loop {
            match self.0.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                other => return other.map_err(source_error),
            }
        }
    }
}

impl Source for DirSource {
    fn list(&self, rel: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        list(&self.path(rel)?)
    }

    fn open(&self, rel: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        Ok(Box::new(HostFile(
            File::open(self.path(rel)?).map_err(source_error)?,
        )))
    }

    fn read_link(&self, rel: &[u8]) -> Result<Vec<u8>, SourceError> {
        let target = fs::read_link(self.path(rel)?).map_err(source_error)?;
        os::to_bytes(target.as_os_str())
    }
}

/// Lists the folder `dir`: the one place that chooses how.
fn list(dir: &Path) -> Result<Vec<SourceEntry>, SourceError> {
    #[cfg(target_os = "macos")]
    {
        bulk::list(dir)
    }
    #[cfg(not(target_os = "macos"))]
    {
        list_by_stat(dir)
    }
}

/// `read_dir`, then one `lstat` for each entry: what every system offers.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn list_by_stat(dir: &Path) -> Result<Vec<SourceEntry>, SourceError> {
    let mut found = Vec::new();
    for item in fs::read_dir(dir).map_err(source_error)? {
        let item = item.map_err(source_error)?;
        let meta = item.metadata().map_err(source_error)?;
        let kind = if meta.file_type().is_symlink() {
            Some(Kind::Symlink)
        } else if meta.is_dir() {
            Some(Kind::Folder)
        } else if meta.is_file() {
            Some(Kind::File)
        } else {
            os::node(&meta)
        };
        found.push(SourceEntry {
            name: os::to_bytes(&item.file_name())?,
            kind,
            mode: os::mode(&meta),
            size: meta.len(),
            modified: os::modified(&meta),
            changed: os::changed(&meta),
            inode: os::inode(&meta),
        });
    }
    Ok(found)
}

/// Lists `dir` by `read_dir` and `lstat`, whatever the system: the reference the bulk listing is
/// tested against.
#[doc(hidden)]
pub fn list_by_stat_for_tests(dir: &Path) -> Result<Vec<SourceEntry>, SourceError> {
    list_by_stat(dir)
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    pub fn from_bytes(b: &[u8]) -> Result<&Path, SourceError> {
        Ok(Path::new(OsStr::from_bytes(b)))
    }

    pub fn to_bytes(s: &OsStr) -> Result<Vec<u8>, SourceError> {
        Ok(s.as_bytes().to_vec())
    }

    pub fn mode(m: &fs::Metadata) -> u32 {
        m.mode() & 0o7777
    }

    pub fn modified(m: &fs::Metadata) -> (i64, u32) {
        (m.mtime(), m.mtime_nsec() as u32)
    }

    pub fn changed(m: &fs::Metadata) -> (i64, u32) {
        (m.ctime(), m.ctime_nsec() as u32)
    }

    pub fn inode(m: &fs::Metadata) -> u64 {
        m.ino()
    }

    /// A FIFO or a socket's node; `None` for a device.
    pub fn node(m: &fs::Metadata) -> Option<Kind> {
        use std::os::unix::fs::FileTypeExt;
        let t = m.file_type();
        if t.is_fifo() {
            Some(Kind::Fifo)
        } else if t.is_socket() {
            Some(Kind::Socket)
        } else {
            None
        }
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use std::ffi::OsStr;
    use std::time::UNIX_EPOCH;

    // Windows names are UTF-16; an image holds bytes, so a name must be valid Unicode.
    pub fn from_bytes(b: &[u8]) -> Result<&Path, SourceError> {
        std::str::from_utf8(b)
            .map(Path::new)
            .map_err(|e| SourceError {
                kind: SourceErrorKind::UnsupportedName,
                detail: e.to_string(),
            })
    }

    pub fn to_bytes(s: &OsStr) -> Result<Vec<u8>, SourceError> {
        s.to_str()
            .map(|s| s.replace('\\', "/").into_bytes())
            .ok_or_else(|| SourceError {
                kind: SourceErrorKind::UnsupportedName,
                detail: format!("{s:?} is not valid Unicode"),
            })
    }

    // Windows has no POSIX modes: folders 755, files 644, read-only files 444.
    pub fn mode(m: &fs::Metadata) -> u32 {
        if m.is_dir() {
            0o755
        } else if m.permissions().readonly() {
            0o444
        } else {
            0o644
        }
    }

    pub fn modified(m: &fs::Metadata) -> (i64, u32) {
        match m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        {
            Some(d) => (d.as_secs() as i64, d.subsec_nanos()),
            None => (0, 0),
        }
    }

    // The standard library gives no change time or file index on Windows: the modification time
    // stands for the change time, and 0 for the inode, so a refresh there compares less.
    pub fn changed(m: &fs::Metadata) -> (i64, u32) {
        modified(m)
    }

    /// Windows lists no FIFO or socket node in a folder.
    pub fn node(_m: &fs::Metadata) -> Option<Kind> {
        None
    }

    pub fn inode(_m: &fs::Metadata) -> u64 {
        0
    }
}
