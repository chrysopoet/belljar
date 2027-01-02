//! Layers (ADR k7qa): copy-on-write writes over an image, in memory the caller gives, laid out as
//! the layer file is, in pages of 16 KiB. [`Layer`] writes; [`LayerView`] reads a layer's bytes,
//! which may come from a program the caller does not trust, checks every reference, and gives the
//! changeset. Neither allocates or calls the host, so the same code runs inside another product's
//! guest.
//!
//! A layer holds one row for each path it touched: a file, a folder, a symlink, or a whiteout
//! for a path removed. Each row keeps its path's modification time, which the caller gives with
//! each operation, since the layer has no clock, and links to the next row of the same folder, so
//! a listing visits only its own folder's rows (ADR k7qa). A file copied up from the image keeps the image's entry for the pages it
//! has not written. Small files share pages; a file of a page or more has page extents. When the
//! pages held in memory pass the caller's budget, a write answers [`LayerError::NeedsSpill`] and
//! changes nothing: the caller writes that range to the layer's file at the same offset, calls
//! [`Layer::spilled`], and writes again. A spilled page is never written again in place.

mod ops;
mod view;
mod write;

pub use view::LayerView;
pub use write::Layer;

use crate::format::{Kind, PAGE, u32_at, u64_at};
use crate::image::{Entry, Image, Number, valid_name};

/// The layer format's magic.
pub const LAYER_MAGIC: [u8; 8] = *b"POETVMLY";
/// The layer format's version.
pub const LAYER_VERSION: u32 = 2;

const ROW_LEN: u64 = 64;
const EXTENT_LEN: u64 = 16;
const NONE: u32 = u32::MAX;
const PAGE_US: usize = PAGE as usize;
/// A checkpoint's magic, and the length of its header: the magic, the image's root digest, five
/// counts, and a keyed hash of the rest, so a damaged checkpoint is refused before it is used.
const CP_MAGIC: [u8; 8] = *b"POETVMCP";
const CP_HEADER: usize = 8 + 32 + 5 * 4 + 8;
const CP_SUM: usize = 60;

/// The longest path a folder rename makes, in bytes: Linux's `PATH_MAX`.
const PATH_MAX: usize = 4096;

/// The smallest room a small file takes in a shared page.
const SMALL_MIN: u32 = 64;

// Header, in page 0.
const L_VERSION: usize = 8;
const L_ROOT: usize = 16;
const L_ENTRIES: usize = 48;
const L_PATHS: usize = 52;
const L_EXTENTS: usize = 56;
const L_DATA_PAGES: usize = 60;
const L_ROWS: usize = 64;
const L_PATHS_USED: usize = 68;
const L_EXTENTS_USED: usize = 72;
const L_DATA_USED: usize = 76;
const L_SHARED_PAGE: usize = 80;
const L_SHARED_USED: usize = 84;
const L_NEXT_NUMBER: usize = 88;
const L_SPILLED: usize = 92;
const L_GENERATION: usize = 96;
const L_TABLES_AT: usize = 104;
const L_FROZEN: usize = 112;
const L_HEADER_END: usize = 116;

// A row.
const R_NUMBER: usize = 0;
const R_KIND: usize = 4;
const R_FLAGS: usize = 5;
const R_MODE: usize = 8;
const R_PATH_OFF: usize = 12;
const R_PATH_LEN: usize = 16;
const R_FIRST_EXTENT: usize = 20;
const R_SIZE: usize = 24;
const R_BASE_LEN: usize = 32;
const R_BASE_NUMBER: usize = 40;
const R_SMALL_PAGE: usize = 44;
/// A small slot's offset and room, 2 bytes each: both are at most a page.
const R_SMALL_OFF: usize = 48;
const R_SMALL_CAP: usize = 50;
/// The next row of the same folder, plus one; 0 ends the folder's rows.
const R_NEXT: usize = 52;
/// The modification time, in nanoseconds since the Unix epoch.
const R_TIME: usize = 56;

const F_WHITEOUT: u8 = 1;
const F_BASE: u8 = 2;
const F_SMALL: u8 = 4;

// An extent: a run of a file's pages held in consecutive layer pages.
const X_FILE_PAGE: usize = 0;
const X_PAGE: usize = 4;
const X_COUNT: usize = 8;
const X_NEXT: usize = 12;

/// How much a layer can hold, fixed when it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    /// Rows: paths the layer touches.
    pub entries: u32,
    /// Bytes of those paths.
    pub path_bytes: u32,
    /// Extents of files' pages.
    pub extents: u32,
    /// Pages of data, of 16 KiB.
    pub data_pages: u32,
}

/// Where each region of a layer lies, worked out from its [`Capacity`]. Every region starts on a
/// page, so a range of pages can be mapped from the layer's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayerLayout {
    /// The capacity it was worked out from.
    pub capacity: Capacity,
    /// Slots of the path index: a power of two, at least twice the rows.
    pub slots: u64,
    /// The rows, from the start of the tables.
    pub rows_off: u64,
    /// The paths, from the start of the tables.
    pub paths_off: u64,
    /// The path index, from the start of the tables.
    pub index_off: u64,
    /// The folder index, from the start of the tables: as many slots as the path index, each
    /// the first row of one folder, plus one.
    pub folders_off: u64,
    /// The extents, from the start of the tables.
    pub extents_off: u64,
    /// Bytes of the tables, which start on page 1 in memory.
    pub tables_len: u64,
    /// The data pages, from the layer's start.
    pub data_off: u64,
    /// Bytes of the layer in memory: the header page, the tables and the data pages.
    pub total: u64,
}

fn pages(bytes: u64) -> Option<u64> {
    Some(bytes.checked_add(PAGE - 1)? / PAGE * PAGE)
}

impl LayerLayout {
    /// The layout for `capacity`, or `None` when it does not fit in 64 bits.
    pub fn new(capacity: Capacity) -> Option<LayerLayout> {
        let c = capacity;
        let slots = (u64::from(c.entries).max(1) * 2).checked_next_power_of_two()?;
        let rows_off = 0;
        let paths_off = rows_off + pages(u64::from(c.entries) * ROW_LEN)?;
        let index_off = paths_off.checked_add(pages(u64::from(c.path_bytes))?)?;
        let folders_off = index_off.checked_add(pages(slots * 4)?)?;
        let extents_off = folders_off.checked_add(pages(slots * 4)?)?;
        let tables_len = extents_off.checked_add(pages(u64::from(c.extents) * EXTENT_LEN)?)?;
        let data_off = PAGE.checked_add(tables_len)?;
        let total = data_off.checked_add(u64::from(c.data_pages).checked_mul(PAGE)?)?;
        Some(LayerLayout {
            capacity,
            slots,
            rows_off,
            paths_off,
            index_off,
            folders_off,
            extents_off,
            tables_len,
            data_off,
            total,
        })
    }
}

/// What the header page of a layer's file says: enough to read the rest of it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHeader {
    /// The layout of the layer's memory, and of its file.
    pub layout: LayerLayout,
    /// Where the tables of the last flush lie in the file: page 1, or after the data pages.
    pub tables_at: u64,
    /// The data pages the layer holds; the file holds each at its offset in memory.
    pub data_pages: u32,
    /// How many times the file was flushed.
    pub generation: u64,
}

impl FileHeader {
    /// Reads the header page of a layer's file over `image`. The tables and pages are checked
    /// later, by [`Layer::resume_file`].
    pub fn read(header: &[u8], image: &Image<'_>) -> Result<FileHeader, LayerError> {
        let h = header.get(..L_HEADER_END).ok_or(LayerError::NotALayer)?;
        if h[..8] != LAYER_MAGIC || u32_at(h, L_VERSION) != LAYER_VERSION {
            return Err(LayerError::NotALayer);
        }
        if h[L_ROOT..L_ROOT + 32] != image.digest() {
            return Err(LayerError::NotALayer);
        }
        let capacity = Capacity {
            entries: u32_at(h, L_ENTRIES),
            path_bytes: u32_at(h, L_PATHS),
            extents: u32_at(h, L_EXTENTS),
            data_pages: u32_at(h, L_DATA_PAGES),
        };
        let layout = LayerLayout::new(capacity).ok_or(LayerError::Damaged)?;
        let tables_at = u64_at(h, L_TABLES_AT);
        if tables_at != PAGE && tables_at != layout.total {
            return Err(LayerError::Damaged);
        }
        let data_pages = u32_at(h, L_DATA_USED);
        if data_pages > capacity.data_pages {
            return Err(LayerError::Damaged);
        }
        Ok(FileHeader {
            layout,
            tables_at,
            data_pages,
            generation: u64_at(h, L_GENERATION),
        })
    }

    /// The parts of the tables the file's last flush wrote, worked out from its header page
    /// `header`, as [`Layer::used_tables`] gives them: what a reader that does not read the tables
    /// whole copies from the slot at `tables_at` (ADR 37g4). A count past the capacity is
    /// refused; the tables themselves are checked later, by [`Layer::resume_file`].
    pub fn used_tables(&self, header: &[u8]) -> Result<[(u64, usize); 5], LayerError> {
        let h = header.get(..L_HEADER_END).ok_or(LayerError::NotALayer)?;
        let cap = self.layout.capacity;
        let (rows, paths, extents) = (
            u32_at(h, L_ROWS),
            u32_at(h, L_PATHS_USED),
            u32_at(h, L_EXTENTS_USED),
        );
        if rows > cap.entries || paths > cap.path_bytes || extents > cap.extents {
            return Err(LayerError::Damaged);
        }
        Ok(used_regions(&self.layout, rows, paths, extents))
    }
}

/// The used parts of the tables of `lay`, with `rows` rows, `paths` path bytes and `extents`
/// extents used: those and both indexes whole, as (offset from the start of the tables, length).
fn used_regions(lay: &LayerLayout, rows: u32, paths: u32, extents: u32) -> [(u64, usize); 5] {
    [
        (lay.rows_off, rows as usize * ROW_LEN as usize),
        (lay.paths_off, paths as usize),
        (lay.index_off, lay.slots as usize * 4),
        (lay.folders_off, lay.slots as usize * 4),
        (lay.extents_off, extents as usize * EXTENT_LEN as usize),
    ]
}

/// Why a layer operation did not happen. Nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerError {
    /// The bytes are not a layer of this version, or not over this image.
    NotALayer,
    /// The layer is damaged: a count, an offset or a reference is wrong.
    Damaged,
    /// The memory given is smaller than the layout needs.
    TooSmall,
    /// No visible entry has this path.
    NotFound,
    /// An entry already has this path.
    Exists,
    /// A folder was needed.
    NotAFolder,
    /// A file or a symlink was needed, and this is a folder.
    IsAFolder,
    /// A file was needed.
    NotAFile,
    /// A symlink was needed.
    NotASymlink,
    /// The folder is not empty.
    NotEmpty,
    /// This folder is not renamed in a layer: it comes from the image, or holds what refers to
    /// it. A program copies it, as across file systems.
    CrossDevice,
    /// A folder cannot be moved under itself.
    IntoItself,
    /// The path is not normalised, or a name in it is not valid.
    BadName,
    /// The layer is full: its rows, path bytes, extents or data pages.
    Full,
    /// The pages in memory passed the budget: write these data pages to the layer's file at the
    /// same offsets, call [`Layer::spilled`], and try again.
    NeedsSpill {
        /// The first data page.
        first: u32,
        /// How many.
        count: u32,
    },
}

impl core::fmt::Display for LayerError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            LayerError::NotALayer => write!(f, "not a poet-vm layer over this image"),
            LayerError::Damaged => write!(f, "the layer is damaged"),
            LayerError::TooSmall => write!(f, "the memory is smaller than the layer's layout"),
            LayerError::NotFound => write!(f, "no such entry"),
            LayerError::Exists => write!(f, "the entry already exists"),
            LayerError::NotAFolder => write!(f, "not a folder"),
            LayerError::IsAFolder => write!(f, "is a folder"),
            LayerError::NotAFile => write!(f, "not a file"),
            LayerError::NotASymlink => write!(f, "not a symlink"),
            LayerError::NotEmpty => write!(f, "the folder is not empty"),
            LayerError::CrossDevice => write!(f, "this folder is not renamed in a layer"),
            LayerError::IntoItself => write!(f, "a folder cannot be moved under itself"),
            LayerError::BadName => write!(f, "the path is not normalised"),
            LayerError::Full => write!(f, "the layer is full"),
            LayerError::NeedsSpill { first, count } => {
                write!(f, "spill data pages {first} to {}", first + count)
            }
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for LayerError {}

/// What a path is, through a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stat {
    /// Its kind.
    pub kind: Kind,
    /// Its permission bits.
    pub mode: u32,
    /// Its size: a file's bytes, a symlink's target length, 0 for a folder.
    pub size: u64,
    /// Its entry number: the image's for a path that was in it, a new one for a new path.
    pub number: Number,
    /// Its modification time, in nanoseconds since the Unix epoch.
    pub modified: i64,
}

/// An image entry's modification time in nanoseconds since the Unix epoch, as a layer keeps it.
pub fn time_of(entry: &Entry<'_>) -> i64 {
    let (s, ns) = entry.modified();
    s.saturating_mul(1_000_000_000)
        .saturating_add(i64::from(ns))
}

fn image_stat(e: &Entry<'_>) -> Stat {
    Stat {
        kind: e.kind(),
        mode: e.mode(),
        size: if e.kind() == Kind::Folder {
            0
        } else {
            e.size()
        },
        number: e.number(),
        modified: time_of(e),
    }
}

/// One change of a layer against its image, or of one image against an earlier one ([`crate::diff`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change<'b> {
    /// The path was in the image, and is no longer.
    Removed,
    /// A folder, new or with a new mode or time.
    Folder {
        /// Its permission bits.
        mode: u32,
        /// Its modification time, in nanoseconds since the Unix epoch.
        modified: i64,
    },
    /// A file, new or written; its bytes are read with [`LayerView::read_at`], or from the later
    /// image.
    File {
        /// Its permission bits.
        mode: u32,
        /// Its size.
        size: u64,
        /// Its modification time, in nanoseconds since the Unix epoch.
        modified: i64,
    },
    /// A symlink, new or replaced.
    Symlink {
        /// Its target.
        target: &'b [u8],
        /// Its modification time, in nanoseconds since the Unix epoch.
        modified: i64,
    },
    /// A node, a FIFO or a socket's node, new or with a new mode or time. It holds no data.
    Node {
        /// [`Kind::Fifo`] or [`Kind::Socket`].
        kind: Kind,
        /// Its permission bits.
        mode: u32,
        /// Its modification time, in nanoseconds since the Unix epoch.
        modified: i64,
    },
}

fn u16_at(b: &[u8], at: usize) -> u32 {
    u32::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

fn put16(b: &mut [u8], at: u64, v: u32) {
    let at = at as usize;
    b[at..at + 2].copy_from_slice(&(v as u16).to_le_bytes());
}

fn get32(b: &[u8], at: u64) -> Result<u32, LayerError> {
    let at = usize::try_from(at).map_err(|_| LayerError::Damaged)?;
    b.get(at..at + 4).ok_or(LayerError::Damaged)?;
    Ok(u32_at(b, at))
}

fn put32(b: &mut [u8], at: u64, v: u32) {
    let at = at as usize;
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

fn put64(b: &mut [u8], at: u64, v: u64) {
    let at = at as usize;
    b[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

fn valid_path(path: &[u8]) -> bool {
    !path.is_empty() && path.split(|&b| b == b'/').all(valid_name)
}

fn parent_of(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[..i],
        None => &[],
    }
}

fn name_of(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|&b| b == b'/') {
        Some(i) => &path[i + 1..],
        None => path,
    }
}

/// A row of a layer, read and checked.
#[derive(Debug, Clone, Copy)]
struct Row<'b> {
    at: u32,
    number: Number,
    kind: Kind,
    flags: u8,
    mode: u32,
    path: &'b [u8],
    first_extent: u32,
    size: u64,
    base_len: u64,
    base_number: Number,
    small_page: u32,
    small_off: u32,
    small_cap: u32,
    next: u32,
    time: i64,
}

impl Row<'_> {
    fn whiteout(&self) -> bool {
        self.flags & F_WHITEOUT != 0
    }
    fn stat(&self) -> Stat {
        Stat {
            kind: self.kind,
            mode: self.mode,
            size: if self.kind == Kind::Folder {
                0
            } else {
                self.size
            },
            number: self.number,
            modified: self.time,
        }
    }
}

/// What a path resolves to through a layer.
enum Visible<'b, 'a> {
    Layer(Row<'b>),
    Image(Entry<'a>),
}
