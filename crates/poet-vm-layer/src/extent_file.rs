//! A file of extents on the machine: written whole or not at all, checked by its digest once, and
//! opened by its layout alone after that, so a caller maps its extents from the file.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use poet_vm_image::build::SourceErrorKind;
use poet_vm_image::extents::{self, Extent, Extents, ExtentsError, Hasher};

use crate::{kind_of, os, sync_ordered};

/// The bytes read or written at a time: one 16 KiB page of carboy, so a page of zeros is left as a
/// hole when a file is written.
const CHUNK: usize = poet_vm_image::PAGE as usize;

/// Why a file of extents could not be written or opened.
#[derive(Debug)]
pub enum ExtentFileError {
    /// The file is not a file of extents, is damaged, or does not have its digest.
    Format(ExtentsError),
    /// The file could not be made, written, synced, renamed, opened or read.
    Io {
        /// The file.
        path: PathBuf,
        /// What a caller can act on.
        kind: SourceErrorKind,
        /// The system's words, for a person.
        detail: String,
    },
}

impl std::fmt::Display for ExtentFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExtentFileError::Format(e) => e.fmt(f),
            ExtentFileError::Io { path, detail, .. } => write!(f, "{}: {detail}", path.display()),
        }
    }
}

impl std::error::Error for ExtentFileError {}

fn io_error(path: &Path, e: io::Error) -> ExtentFileError {
    ExtentFileError::Io {
        path: path.to_path_buf(),
        kind: kind_of(&e),
        detail: e.to_string(),
    }
}

/// A file of extents ([`carboy::extents`]): named runs of bytes, each on a 16 KiB boundary, with
/// one digest over them all. The bytes mean nothing to carboy.
pub struct ExtentFile {
    path: PathBuf,
    file: File,
    head: Vec<u8>,
    len: u64,
}

impl ExtentFile {
    /// Writes `extents` (a name and its bytes, names in rising order) to a new file at `path`,
    /// written beside it under another name, synced and renamed into place, so a failure leaves
    /// whatever was at `path` before. A page of zeros inside an extent is left as a hole of the
    /// file, which reads as zeros and holds no disk on a file system with holes.
    pub fn write(path: &Path, extents: &[(u64, &[u8])]) -> Result<ExtentFile, ExtentFileError> {
        let rows: Vec<(u64, u64)> = extents.iter().map(|(n, b)| (*n, b.len() as u64)).collect();
        let mut head = vec![0u8; extents::HEADER + rows.len() * extents::ROW];
        let file_len =
            extents::write_head(&mut head, &rows, &[0; 32]).map_err(ExtentFileError::Format)?;
        let mut hasher = Hasher::new(&head);
        for (_, bytes) in extents {
            hasher.update(bytes);
        }
        let digest = hasher.finish();
        extents::write_head(&mut head, &rows, &digest).map_err(ExtentFileError::Format)?;
        let view = Extents::open(&head, file_len).map_err(ExtentFileError::Format)?;
        let temp = temp_beside(path);
        let written = (|| -> io::Result<()> {
            let file = File::create(&temp)?;
            file.set_len(file_len)?;
            os::write_all_at(&file, &head, 0)?;
            for (e, (_, bytes)) in view.iter().zip(extents) {
                for (i, chunk) in bytes.chunks(CHUNK).enumerate() {
                    if chunk.iter().any(|&b| b != 0) {
                        os::write_all_at(&file, chunk, e.offset + (i * CHUNK) as u64)?;
                    }
                }
            }
            sync_ordered(&file)?;
            fs::rename(&temp, path)
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&temp);
            return Err(io_error(path, e));
        }
        let file = File::open(path).map_err(|e| io_error(path, e))?;
        Ok(ExtentFile {
            path: path.to_path_buf(),
            file,
            head,
            len: file_len,
        })
    }

    /// Opens the file at `path` and checks it whole: its layout, its digest, which reads every
    /// byte of its extents, and the padding between them, which must be zero. A damaged file is
    /// refused here.
    pub fn open(path: &Path) -> Result<ExtentFile, ExtentFileError> {
        let opened = ExtentFile::open_unchecked(path)?;
        let view = opened.extents();
        let mut hasher = Hasher::new(&opened.head);
        // Release the verification window on return, including errors. Keep
        // reading from the file so truncation remains an ordinary I/O error.
        let mut buf = memmap2::MmapMut::map_anon(CHUNK * 64).map_err(|err| io_error(path, err))?;
        // The bytes between the table and the first extent, and after each extent to its page's
        // end, are zero: a caller maps whole pages, so they are checked as the extents are.
        let mut padding = |from: u64, to: u64| -> Result<(), ExtentFileError> {
            let pad = &mut buf[..(to - from) as usize];
            os::read_exact_at(&opened.file, pad, from).map_err(|err| io_error(path, err))?;
            if pad.iter().any(|&b| b != 0) {
                return Err(ExtentFileError::Format(ExtentsError::Digest));
            }
            Ok(())
        };
        let first = extents::data_start(view.len() as u64).unwrap_or(0);
        padding(opened.head.len() as u64, first.min(opened.len))?;
        for e in view.iter() {
            let end = e.offset + e.len;
            padding(end, end.div_ceil(poet_vm_image::PAGE) * poet_vm_image::PAGE)?;
        }
        for e in view.iter() {
            let mut done = 0u64;
            while done < e.len {
                let n = (e.len - done).min(buf.len() as u64) as usize;
                os::read_exact_at(&opened.file, &mut buf[..n], e.offset + done)
                    .map_err(|err| io_error(path, err))?;
                hasher.update(&buf[..n]);
                done += n as u64;
            }
        }
        if hasher.finish() != view.digest() {
            return Err(ExtentFileError::Format(ExtentsError::Digest));
        }
        Ok(opened)
    }

    /// Opens the file at `path` and checks its layout alone, which costs the same for every size:
    /// for a file its caller has checked with [`ExtentFile::open`] and knows to be unchanged.
    pub fn open_unchecked(path: &Path) -> Result<ExtentFile, ExtentFileError> {
        let file = File::open(path).map_err(|e| io_error(path, e))?;
        let len = file.metadata().map_err(|e| io_error(path, e))?.len();
        let mut header = [0u8; extents::HEADER];
        os::read_exact_at(&file, &mut header, 0)
            .map_err(|_| ExtentFileError::Format(ExtentsError::Damaged))?;
        let head_len = extents::head_len(&header).map_err(ExtentFileError::Format)?;
        let mut head = vec![0u8; head_len];
        os::read_exact_at(&file, &mut head, 0)
            .map_err(|_| ExtentFileError::Format(ExtentsError::Damaged))?;
        Extents::open(&head, len).map_err(ExtentFileError::Format)?;
        Ok(ExtentFile {
            path: path.to_path_buf(),
            file,
            head,
            len,
        })
    }

    /// The extents, by name.
    pub fn extents(&self) -> Extents<'_> {
        // Checked when the value was made, and the head does not change.
        Extents::open(&self.head, self.len).expect("the head was checked")
    }

    /// The digest the file names, which [`ExtentFile::open`] checked.
    pub fn digest(&self) -> [u8; 32] {
        self.extents().digest()
    }

    /// The open file, for a caller that maps its extents.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// Where it is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A copy of the bytes of `extent`, one of this file's.
    pub fn read(&self, extent: Extent) -> Result<Vec<u8>, ExtentFileError> {
        let mut out = vec![0u8; extent.len as usize];
        os::read_exact_at(&self.file, &mut out, extent.offset)
            .map_err(|e| io_error(&self.path, e))?;
        Ok(out)
    }
}

/// A name beside `path` for writing it before the rename.
fn temp_beside(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.{}.tmp", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("carboy-extents-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    #[test]
    fn a_written_file_opens_checked_and_gives_each_extent_back() {
        let dir = scratch("roundtrip");
        let path = dir.join("x.ext");
        let mut big = vec![0u8; 5 * CHUNK + 3];
        big[2 * CHUNK + 9] = 7;
        big[5 * CHUNK + 2] = 1;
        let written =
            ExtentFile::write(&path, &[(1, b"state"), (0x8_0000_0000, &big)]).expect("written");
        let opened = ExtentFile::open(&path).expect("opens checked");
        assert_eq!(opened.digest(), written.digest());
        let all: Vec<Extent> = opened.extents().iter().collect();
        assert_eq!(all.len(), 2);
        assert_eq!(opened.read(all[0]).unwrap(), b"state");
        assert_eq!(opened.read(all[1]).unwrap(), big);
        assert_eq!(all[1].offset % poet_vm_image::PAGE, 0);
        assert!(
            !dir.join(format!(".x.ext.{}.tmp", std::process::id()))
                .exists()
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verification_reads_the_short_tail_after_a_full_window() {
        let dir = scratch("tail");
        let path = dir.join("x.ext");
        let data = vec![7; CHUNK * 64 + 1];
        let written = ExtentFile::write(&path, &[(1, &data), (2, b"end")]).unwrap();
        let extent = written.extents().iter().next().unwrap();
        assert_eq!(ExtentFile::open(&path).unwrap().digest(), written.digest());
        drop(written);
        let mut bytes = fs::read(&path).unwrap();
        bytes[(extent.offset + extent.len - 1) as usize] ^= 1;
        fs::write(&path, bytes).unwrap();
        assert!(matches!(
            ExtentFile::open(&path),
            Err(ExtentFileError::Format(ExtentsError::Digest))
        ));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_byte_of_an_extent_is_refused_by_the_checked_open_only() {
        let dir = scratch("damage");
        let path = dir.join("x.ext");
        let written = ExtentFile::write(&path, &[(3, &[9u8; 100])]).expect("written");
        let at = written.extents().iter().next().unwrap().offset + 50;
        drop(written);
        let mut bytes = fs::read(&path).unwrap();
        bytes[at as usize] ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert!(matches!(
            ExtentFile::open(&path),
            Err(ExtentFileError::Format(ExtentsError::Digest))
        ));
        assert!(
            ExtentFile::open_unchecked(&path).is_ok(),
            "its layout is whole"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_changed_byte_of_padding_is_refused_too() {
        let dir = scratch("padding");
        let path = dir.join("x.ext");
        let written = ExtentFile::write(&path, &[(3, &[9u8; 100])]).expect("written");
        let e = written.extents().iter().next().unwrap();
        drop(written);
        for at in [
            e.offset - 1,
            e.offset + e.len,
            e.offset + poet_vm_image::PAGE - 1,
        ] {
            let mut bytes = fs::read(&path).unwrap();
            bytes[at as usize] ^= 1;
            let bad = dir.join("bad.ext");
            fs::write(&bad, &bytes).unwrap();
            assert!(
                matches!(
                    ExtentFile::open(&bad),
                    Err(ExtentFileError::Format(ExtentsError::Digest))
                ),
                "byte {at}"
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The disk a file holds, in bytes, where the system says (Unix); `None` elsewhere.
    #[cfg(unix)]
    fn disk_bytes(path: &Path) -> Option<u64> {
        use std::os::unix::fs::MetadataExt;
        Some(fs::metadata(path).ok()?.blocks() * 512)
    }

    #[cfg(not(unix))]
    fn disk_bytes(_: &Path) -> Option<u64> {
        None
    }

    #[test]
    fn a_page_of_zeros_is_a_hole() {
        let dir = scratch("holes");
        let path = dir.join("x.ext");
        let mut memory = vec![0u8; 64 << 20];
        memory[10 * CHUNK + 1] = 3;
        let written = ExtentFile::write(&path, &[(0x8_0000_0000, &memory)]).expect("written");
        let e = written.extents().iter().next().unwrap();
        assert_eq!(written.read(e).unwrap(), memory, "a hole reads as zeros");
        assert!(ExtentFile::open(&path).is_ok(), "and has its digest");
        // A file system without holes (Wine's, FAT) keeps the zeros; the system then says nothing
        // smaller.
        if let Some(disk) = disk_bytes(&path)
            && (cfg!(target_os = "macos") || cfg!(target_os = "linux"))
        {
            assert!(disk < 1 << 20, "{disk} bytes of disk");
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_out_of_order_write_nothing() {
        let dir = scratch("order");
        let path = dir.join("x.ext");
        assert!(matches!(
            ExtentFile::write(&path, &[(2, b"a"), (1, b"b")]),
            Err(ExtentFileError::Format(ExtentsError::Order))
        ));
        assert!(!path.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_cannot_be_written_leaves_none_and_a_missing_one_is_not_found() {
        let dir = scratch("unwritable");
        let path = dir.join("no/such/folder/x.ext");
        assert!(matches!(
            ExtentFile::write(&path, &[(1, b"a")]),
            Err(ExtentFileError::Io { .. })
        ));
        assert!(matches!(
            ExtentFile::open(&dir.join("missing.ext")),
            Err(ExtentFileError::Io {
                kind: SourceErrorKind::NotFound,
                ..
            })
        ));
        fs::write(dir.join("short.ext"), b"CARB").unwrap();
        assert!(matches!(
            ExtentFile::open(&dir.join("short.ext")),
            Err(ExtentFileError::Format(ExtentsError::Damaged))
        ));
        fs::remove_dir_all(&dir).unwrap();
    }
}
