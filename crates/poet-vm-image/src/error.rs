//! `poet-vm-image` errors. Each has a constant identity, its variant; the text is for people.

use core::fmt;

/// The part of an image that a damaged image got wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The fixed header.
    Header,
    /// The table of entries.
    Entries,
    /// The table from entry number to row.
    Numbers,
    /// The table of digests.
    Digests,
    /// The table of host inodes and change times.
    Stats,
    /// The region of paths.
    Paths,
    /// The stored path index.
    Index,
    /// The region of file data.
    Data,
    /// The table of shared images.
    Shared,
}

/// An error from reading an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The bytes do not start with an image's magic.
    NotAnImage,
    /// The image is of a format version this poet-vm does not read.
    UnsupportedVersion {
        /// The version in the image.
        found: u32,
    },
    /// The image is damaged: a size, an offset or a reference in `part` is wrong.
    Damaged {
        /// Where.
        part: Part,
    },
    /// The image keeps unchanged files' data in a base image, which was not given.
    NeedsBase {
        /// The base's root digest.
        digest: [u8; 32],
    },
    /// The base given is not the one the image names.
    WrongBase {
        /// The root digest the image names.
        digest: [u8; 32],
    },
    /// The image takes files from a shared image, which was not given.
    NeedsShared {
        /// The shared image's root digest.
        digest: [u8; 32],
    },
    /// A shared image given is not the one the image names at its place, is not whole, or is
    /// one more than the image names.
    WrongShared {
        /// The root digest the image names there, or the given image's when it names none.
        digest: [u8; 32],
    },
    /// No entry has this entry number.
    NoSuchEntry {
        /// The entry number asked for.
        number: u32,
    },
    /// The entry is not a file, so it has no data to read.
    NotAFile {
        /// The entry.
        number: u32,
    },
    /// The entry is not a folder, so it has no listing.
    NotAFolder {
        /// The entry.
        number: u32,
    },
    /// The entry is not a symlink, so it has no target.
    NotASymlink {
        /// The entry.
        number: u32,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAnImage => write!(f, "not a poet-vm image"),
            Error::UnsupportedVersion { found } => {
                write!(
                    f,
                    "image format version {found} is not read by this poet-vm"
                )
            }
            Error::NeedsBase { .. } => write!(f, "the image needs its base image"),
            Error::WrongBase { .. } => {
                write!(f, "the base image given is not the one the image names")
            }
            Error::NeedsShared { .. } => write!(f, "the image needs a shared image"),
            Error::WrongShared { .. } => {
                write!(f, "a shared image given is not the one the image names")
            }
            Error::Damaged { part } => write!(f, "the image is damaged in its {part:?}"),
            Error::NoSuchEntry { number } => write!(f, "no entry has number {number}"),
            Error::NotAFile { number } => write!(f, "entry {number} is not a file"),
            Error::NotAFolder { number } => write!(f, "entry {number} is not a folder"),
            Error::NotASymlink { number } => write!(f, "entry {number} is not a symlink"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Error {}
