//! The sidecar of a carboy image: the EROFS metadata a Linux kernel mounts, written from the image
//! (ADR cswv, question Q2 of ADR k7qa).
//!
//! The kernel reads a tree from EROFS metadata: superblock, inodes, directory blocks and file data
//! in whole blocks. A sidecar holds that metadata, and points each file of 16 KiB or more at the
//! image's own data, which carboy already places on a 16 KiB boundary. A smaller file has no
//! alignment in the image, so its bytes are copied into the sidecar. The image is unchanged: the
//! sidecar names it as its extra device, and the kernel is given both files:
//!
//! ```text
//! mount -t erofs -o device=IMAGE SIDECAR DIR
//! ```
//!
//! The library holds no file of its own beyond the sidecar it writes, and needs no command. It
//! depends on `carboy` alone, and writes where its caller says.
//!
//! # Start here
//!
//! Make the sidecar of an image, in memory or beside a path:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let mut tree = poet_vm_testkit::image::FakeTree::new();
//! tree.file(b"notes/todo.txt", b"write the sidecar\n");
//! let bytes = poet_vm_testkit::image::image_of(&tree, 1);
//! let image = poet_vm_image::Image::open(&bytes)?;
//!
//! let sidecar = poet_vm_erofs::sidecar(&image)?;
//! assert_eq!(sidecar.bytes.len() as u64, sidecar.stats.len);
//! # Ok(())
//! # }
//! ```

#![warn(missing_docs)]

mod layout;

use std::fmt;
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use poet_vm_image::Image;

use layout::{BLK, INCOMPAT_DEVICE_TABLE, MAGIC, Plan, put16, put32, put64};

/// Where the superblock's device slot is: the ninth 128-byte slot, after the superblock.
const DEVICE_SLOT: usize = 9 * 128;

/// What a sidecar holds: its bytes and what they are made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    /// The sidecar's bytes, to write to a file.
    pub bytes: Vec<u8>,
    /// What the bytes are made of.
    pub stats: Stats,
}

/// What a sidecar is made of, in bytes unless a field says otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Stats {
    /// The length of the sidecar.
    pub len: u64,
    /// The number of inodes: one for each entry of the image.
    pub inodes: u64,
    /// The metadata other than the copied data: superblock, inodes, directory blocks.
    pub meta_bytes: u64,
    /// The tails of small files, copied inline after their inodes.
    pub inline_bytes: u64,
    /// The whole blocks of small files, copied into the metadata.
    pub copied_bytes: u64,
    /// The bytes of files of 16 KiB or more, which the sidecar points at in the image.
    pub referenced_bytes: u64,
}

/// Why a sidecar could not be made or written. Each variant is one outcome a caller acts on.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The image keeps unchanged files' data in its base, which a sidecar cannot name yet: the
    /// base would be a second extra device.
    NeedsBase {
        /// The root digest of the base the image names.
        digest: [u8; 32],
    },
    /// The image takes files from a shared image, which a sidecar cannot name: the shared image
    /// would be another extra device.
    NeedsShared {
        /// The root digest of the shared image.
        digest: [u8; 32],
    },
    /// The image is not a carboy image, or is damaged.
    Image(poet_vm_image::Error),
    /// The image or one of its files is too large for the layout.
    TooLarge,
    /// The sidecar could not be written at `path`.
    Write {
        /// The path asked for.
        path: PathBuf,
        /// What the file system said.
        source: io::Error,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NeedsBase { digest } => {
                write!(f, "the image keeps its data in a base ")?;
                for b in &digest[..8] {
                    write!(f, "{b:02x}")?;
                }
                write!(
                    f,
                    "..., and a sidecar needs an image that holds its own data"
                )
            }
            Error::NeedsShared { digest } => {
                write!(f, "the image takes files from a shared image ")?;
                for b in &digest[..8] {
                    write!(f, "{b:02x}")?;
                }
                write!(
                    f,
                    "..., and a sidecar needs an image that holds its own data"
                )
            }
            Error::Image(e) => e.fmt(f),
            Error::TooLarge => write!(
                f,
                "the image or one of its files is too large for the sidecar"
            ),
            Error::Write { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Image(e) => Some(e),
            Error::Write { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl From<poet_vm_image::Error> for Error {
    fn from(e: poet_vm_image::Error) -> Error {
        Error::Image(e)
    }
}

/// Makes the sidecar of `image` in memory. The image is read, never changed.
pub fn sidecar(image: &Image<'_>) -> Result<Sidecar, Error> {
    let image_len = image.layout().total;
    if image_len.div_ceil(BLK) > u64::from(u32::MAX) {
        return Err(Error::TooLarge);
    }
    let plan = Plan::new(image)?;
    // Block 0 holds the superblock and the device slot; the metadata follows from block 1, and
    // the image is the extra device, mapped after the sidecar's own blocks.
    let meta_blk = 1u64;
    let side_blocks = meta_blk + plan.meta_blocks();
    let device_at = side_blocks;
    let (meta, mut stats) = plan.write(meta_blk, device_at)?;
    let mut out = vec![0u8; (meta_blk * BLK) as usize];
    out.extend_from_slice(&meta);

    let mut sb = vec![0u8; 128];
    put32(&mut sb, 0, MAGIC);
    sb[12] = 12; // 4 KiB blocks
    put16(&mut sb, 14, plan.root_nid() as u16);
    put64(&mut sb, 16, plan.inode_count());
    put64(&mut sb, 24, plan.epoch() as u64);
    put32(&mut sb, 36, side_blocks as u32);
    put32(&mut sb, 40, meta_blk as u32);
    sb[48..64].copy_from_slice(&image.digest()[..16]);
    put32(&mut sb, 80, INCOMPAT_DEVICE_TABLE);
    put16(&mut sb, 86, 1);
    put16(&mut sb, 88, 9);
    out[1024..1024 + sb.len()].copy_from_slice(&sb);

    // The device slot: the image's blocks, and where they are mapped.
    put32(&mut out, DEVICE_SLOT + 64, image_len.div_ceil(BLK) as u32);
    put32(&mut out, DEVICE_SLOT + 68, device_at as u32);

    stats.len = out.len() as u64;
    Ok(Sidecar { bytes: out, stats })
}

/// Writes the sidecar of `image` to `out`, whole or not at all: it is written beside `out` under
/// another name, synced and renamed into place. Returns what it is made of.
pub fn write_sidecar(image: &Image<'_>, out: &Path) -> Result<Stats, Error> {
    let made = sidecar(image)?;
    let temp = partial(out);
    let result = (|| -> io::Result<()> {
        let mut file = File::create(&temp)?;
        file.write_all(&made.bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, out)
    })();
    if let Err(source) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(Error::Write {
            path: out.to_path_buf(),
            source,
        });
    }
    Ok(made.stats)
}

fn partial(out: &Path) -> PathBuf {
    let mut s = out.as_os_str().to_owned();
    s.push(".partial");
    PathBuf::from(s)
}
