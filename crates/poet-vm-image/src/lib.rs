//! `poet-vm-image` packs a folder into one immutable image, read in place by every reader that maps it.
//!
//! An image holds the folder's paths, kinds, modes and file contents, a SHA-256 for each file and a
//! Merkle root over the tree. Each entry has an entry number, the handle a reader opens, reads and
//! records with. A stored path index finds a path with one keyed hash, and [`resolve`] follows
//! `.`, `..` and symlinks within the image. A [`ReadSet`] records what a reader read, and the paths
//! it looked for and did not find. [`diff`] gives what changed between two images, as a layer
//! gives its changeset, from their tables alone.
//!
//! Reading needs no standard library and allocates nothing, so the same code reads an image on the
//! host and inside another product's guest; build it with `default-features = false`. Making an
//! image needs the `std` feature, on by default: [`build::snapshot`] lists a folder through the
//! [`build::Source`] port and writes through the [`build::Sink`] port. The crate `poet-vm-layer`
//! implements both on the machine, and maps an image file.
//!
//! # Start here
//!
//! Pack a folder, map the image, find a file and read it:
//!
//! ```
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let folder = std::env::temp_dir().join(format!("poet-vm-doc-{}", std::process::id()));
//! # std::fs::create_dir_all(folder.join("src"))?;
//! # std::fs::write(folder.join("src/main.rs"), "fn main() {}\n")?;
//! # let image_path = folder.with_extension("img");
//! let made = poet_vm_layer::snapshot(&poet_vm_layer::DirSource::new(&folder), &image_path)?;
//! let mapped = poet_vm_layer::MappedImage::open(&image_path)?;
//! let image = mapped.image();
//! assert_eq!(image.digest(), made.digest);
//!
//! let main = image.find(b"src/main.rs")?.expect("packed");
//! let mut buf = [0u8; 64];
//! let n = image.read_at(&main, 0, &mut buf)?;
//! assert_eq!(&buf[..n], b"fn main() {}\n");
//! # std::fs::remove_dir_all(&folder)?;
//! # std::fs::remove_file(&image_path)?;
//! # Ok(())
//! # }
//! ```
//!
//! The format is version 2, described in the crate's README.

#![cfg_attr(not(feature = "std"), no_std)]
#![warn(missing_docs)]

#[cfg(feature = "std")]
pub mod build;
mod diff;
mod error;
pub mod extents;
mod format;
mod image;
#[cfg(feature = "std")]
pub mod journal;
pub mod layer;
#[cfg(feature = "std")]
pub mod place;
mod readset;
mod resolve;
mod sip;
#[cfg(feature = "std")]
pub mod tree;
#[cfg(feature = "std")]
pub mod workspace;

pub use diff::diff;
pub use error::{Error, Part};
pub use format::{
    HEADER_SIZE, Kind, Layout, MAGIC, MAX_LINKS, MAX_SHARED, PAGE, VERSION, slots_for,
};
pub use image::{Children, Entry, Holder, Image, Number, valid_name};
pub use readset::{Access, DEFAULT_MISSES, ReadSet, miss_hash};
pub use resolve::{Last, Stop, resolve};
