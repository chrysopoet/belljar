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

use crate::format::{Kind, PAGE, u32_at, u64_at};
use crate::image::{Entry, Image, Number, valid_name};
use crate::sip;

/// The layer format's magic.
pub const LAYER_MAGIC: [u8; 8] = *b"CARBOYLY";
/// The layer format's version.
pub const LAYER_VERSION: u32 = 2;

const ROW_LEN: u64 = 64;
const EXTENT_LEN: u64 = 16;
const NONE: u32 = u32::MAX;
const PAGE_US: usize = PAGE as usize;
/// A checkpoint's magic, and the length of its header: the magic, the image's root digest, five
/// counts, and a keyed hash of the rest, so a damaged checkpoint is refused before it is used.
const CP_MAGIC: [u8; 8] = *b"CARBOYCP";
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
            LayerError::NotALayer => write!(f, "not a carboy layer over this image"),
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

/// A layer's bytes, read: the code [`Layer`] and [`LayerView`] share. Every read is checked
/// against the header, so damaged bytes give [`LayerError::Damaged`], never a panic.
#[derive(Clone, Copy)]
struct Bytes<'b, 'i, 'a> {
    b: &'b [u8],
    image: &'i Image<'a>,
    lay: LayerLayout,
    tables: u64,
    key: [u8; 16],
}

impl<'b, 'i, 'a> Bytes<'b, 'i, 'a> {
    fn open(b: &'b [u8], image: &'i Image<'a>) -> Result<Bytes<'b, 'i, 'a>, LayerError> {
        let header = b.get(..L_HEADER_END).ok_or(LayerError::NotALayer)?;
        if header[..8] != LAYER_MAGIC || u32_at(header, L_VERSION) != LAYER_VERSION {
            return Err(LayerError::NotALayer);
        }
        if header[L_ROOT..L_ROOT + 32] != image.digest() {
            return Err(LayerError::NotALayer);
        }
        let capacity = Capacity {
            entries: u32_at(header, L_ENTRIES),
            path_bytes: u32_at(header, L_PATHS),
            extents: u32_at(header, L_EXTENTS),
            data_pages: u32_at(header, L_DATA_PAGES),
        };
        let lay = LayerLayout::new(capacity).ok_or(LayerError::Damaged)?;
        let tables = u64_at(header, L_TABLES_AT);
        // The tables are in place (page 1) in memory, or in a file's second slot after the data.
        if tables != PAGE && tables != lay.total {
            return Err(LayerError::Damaged);
        }
        let end = tables
            .checked_add(lay.tables_len)
            .ok_or(LayerError::Damaged)?;
        if (b.len() as u64) < lay.total.max(end) {
            return Err(LayerError::Damaged);
        }
        let used = |at: usize, cap: u32| -> Result<u32, LayerError> {
            let v = u32_at(header, at);
            if v > cap {
                Err(LayerError::Damaged)
            } else {
                Ok(v)
            }
        };
        used(L_ROWS, capacity.entries)?;
        used(L_PATHS_USED, capacity.path_bytes)?;
        used(L_EXTENTS_USED, capacity.extents)?;
        let data_used = used(L_DATA_USED, capacity.data_pages)?;
        if u32_at(header, L_SPILLED) > data_used || u32_at(header, L_FROZEN) > data_used {
            return Err(LayerError::Damaged);
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&image.digest()[..16]);
        Ok(Bytes {
            b,
            image,
            lay,
            tables,
            key,
        })
    }

    fn h32(&self, at: usize) -> u32 {
        u32_at(self.b, at)
    }

    fn rows(&self) -> u32 {
        self.h32(L_ROWS)
    }

    fn data_used(&self) -> u32 {
        self.h32(L_DATA_USED)
    }

    fn row(&self, at: u32) -> Result<Row<'b>, LayerError> {
        if at >= self.rows() {
            return Err(LayerError::Damaged);
        }
        let r = self.tables + self.lay.rows_off + u64::from(at) * ROW_LEN;
        let raw = self
            .b
            .get(r as usize..(r + ROW_LEN) as usize)
            .ok_or(LayerError::Damaged)?;
        let kind = Kind::from_byte(raw[R_KIND]).ok_or(LayerError::Damaged)?;
        let flags = raw[R_FLAGS];
        if flags & !(F_WHITEOUT | F_BASE | F_SMALL) != 0 {
            return Err(LayerError::Damaged);
        }
        let path_off = u64::from(u32_at(raw, R_PATH_OFF));
        let path_len = u64::from(u32_at(raw, R_PATH_LEN));
        if path_off + path_len > u64::from(self.h32(L_PATHS_USED)) {
            return Err(LayerError::Damaged);
        }
        let p = self.tables + self.lay.paths_off + path_off;
        let path = self
            .b
            .get(p as usize..(p + path_len) as usize)
            .ok_or(LayerError::Damaged)?;
        if !valid_path(path) {
            return Err(LayerError::Damaged);
        }
        let row = Row {
            at,
            number: u32_at(raw, R_NUMBER),
            kind,
            flags,
            mode: u32_at(raw, R_MODE) & 0o7777,
            path,
            first_extent: u32_at(raw, R_FIRST_EXTENT),
            size: u64_at(raw, R_SIZE),
            base_len: u64_at(raw, R_BASE_LEN),
            base_number: u32_at(raw, R_BASE_NUMBER),
            small_page: u32_at(raw, R_SMALL_PAGE),
            small_off: u16_at(raw, R_SMALL_OFF),
            small_cap: u16_at(raw, R_SMALL_CAP),
            next: u32_at(raw, R_NEXT),
            time: u64_at(raw, R_TIME) as i64,
        };
        if row.next > self.rows() {
            return Err(LayerError::Damaged);
        }
        if row.flags & F_SMALL != 0 {
            let end = u64::from(row.small_off) + u64::from(row.small_cap);
            if row.small_page >= self.data_used()
                || end > PAGE
                || row.size > u64::from(row.small_cap)
            {
                return Err(LayerError::Damaged);
            }
        }
        if row.flags & F_BASE != 0 && row.base_len > row.size {
            return Err(LayerError::Damaged);
        }
        if row.kind.is_node() && (row.flags & (F_BASE | F_SMALL) != 0 || row.size != 0) {
            return Err(LayerError::Damaged);
        }
        Ok(row)
    }

    /// The row of `path`, through the path index.
    fn find_row(&self, path: &[u8]) -> Result<Option<Row<'b>>, LayerError> {
        let mask = self.lay.slots - 1;
        let mut at = sip::hash(&self.key, &[path]) & mask;
        for _ in 0..self.lay.slots {
            let slot = get32(self.b, self.tables + self.lay.index_off + at * 4)?;
            if slot == 0 {
                return Ok(None);
            }
            let row = self.row(slot - 1)?;
            if row.path == path {
                return Ok(Some(row));
            }
            at = (at + 1) & mask;
        }
        Ok(None)
    }

    /// The most recent row of the folder `folder`, through the folder index: the head of the
    /// rows linked by their next row. A head whose path is not in the folder is damage.
    fn folder_head(&self, folder: &[u8]) -> Result<Option<Row<'b>>, LayerError> {
        Ok(self.folder_slot(folder)?.1)
    }

    /// The slot of the folder index that holds `folder`, or the empty slot where it would go, and
    /// its head row.
    fn folder_slot(&self, folder: &[u8]) -> Result<(u64, Option<Row<'b>>), LayerError> {
        let mask = self.lay.slots - 1;
        let mut at = sip::hash(&self.key, &[folder]) & mask;
        for _ in 0..self.lay.slots {
            let slot = get32(self.b, self.tables + self.lay.folders_off + at * 4)?;
            if slot == 0 {
                return Ok((at, None));
            }
            let row = self.row(slot - 1)?;
            if parent_of(row.path) == folder {
                return Ok((at, Some(row)));
            }
            at = (at + 1) & mask;
        }
        // Every slot holds another folder: there are at least twice as many slots as rows.
        Err(LayerError::Damaged)
    }

    /// Calls `f` with each row of the folder `folder`, newest first. A chain longer than the rows,
    /// or holding another folder's row, is damage.
    fn folder_rows(
        &self,
        folder: &[u8],
        f: &mut dyn FnMut(Row<'b>) -> Result<(), LayerError>,
    ) -> Result<(), LayerError> {
        let mut next = self.folder_head(folder)?;
        let mut steps = 0u32;
        while let Some(r) = next {
            steps += 1;
            if steps > self.rows() || parent_of(r.path) != folder {
                return Err(LayerError::Damaged);
            }
            next = match r.next {
                0 => None,
                n => Some(self.row(n - 1)?),
            };
            f(r)?;
        }
        Ok(())
    }

    fn visible(&self, path: &[u8]) -> Result<Option<Visible<'b, 'a>>, LayerError> {
        if path.is_empty() {
            return Ok(match self.find_row(path)? {
                Some(r) => Some(Visible::Layer(r)),
                None => Some(Visible::Image(
                    self.image.root().map_err(|_| LayerError::Damaged)?,
                )),
            });
        }
        if let Some(r) = self.find_row(path)? {
            return Ok((!r.whiteout()).then_some(Visible::Layer(r)));
        }
        match self.image.find(path) {
            Ok(Some(e)) => Ok(Some(Visible::Image(e))),
            Ok(None) => Ok(None),
            Err(_) => Err(LayerError::Damaged),
        }
    }

    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        match self.visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Layer(r) => Ok(r.stat()),
            Visible::Image(e) => Ok(image_stat(&e)),
        }
    }

    fn page(&self, page: u32) -> Result<&'b [u8], LayerError> {
        if page >= self.data_used() {
            return Err(LayerError::Damaged);
        }
        let at = self.lay.data_off + u64::from(page) * PAGE;
        self.b
            .get(at as usize..(at + PAGE) as usize)
            .ok_or(LayerError::Damaged)
    }

    /// The layer page holding the file page `k` of `row`, the most recent extent first.
    fn page_of(&self, row: &Row<'_>, k: u32) -> Result<Option<u32>, LayerError> {
        let mut x = row.first_extent;
        let mut steps = 0u32;
        while x != NONE {
            if x >= self.h32(L_EXTENTS_USED) || steps > self.lay.capacity.extents {
                return Err(LayerError::Damaged);
            }
            let at = self.tables + self.lay.extents_off + u64::from(x) * EXTENT_LEN;
            let file_page = get32(self.b, at + X_FILE_PAGE as u64)?;
            let count = get32(self.b, at + X_COUNT as u64)?;
            if k >= file_page && u64::from(k) < u64::from(file_page) + u64::from(count) {
                let p = get32(self.b, at + X_PAGE as u64)?
                    .checked_add(k - file_page)
                    .ok_or(LayerError::Damaged)?;
                return Ok(Some(p));
            }
            x = get32(self.b, at + X_NEXT as u64)?;
            steps += 1;
        }
        Ok(None)
    }

    fn small(&self, row: &Row<'_>) -> Result<&'b [u8], LayerError> {
        let page = self.page(row.small_page)?;
        let off = row.small_off as usize;
        page.get(off..off + row.size as usize)
            .ok_or(LayerError::Damaged)
    }

    fn read_row(&self, row: &Row<'_>, offset: u64, buf: &mut [u8]) -> Result<usize, LayerError> {
        if row.kind != Kind::File {
            return Err(LayerError::NotAFile);
        }
        if offset >= row.size {
            return Ok(0);
        }
        let n = buf.len().min((row.size - offset) as usize);
        if row.flags & F_SMALL != 0 {
            let s = self.small(row)?;
            buf[..n].copy_from_slice(&s[offset as usize..offset as usize + n]);
            return Ok(n);
        }
        let base = if row.flags & F_BASE != 0 {
            let e = self
                .image
                .entry(row.base_number)
                .map_err(|_| LayerError::Damaged)?;
            Some(self.image.content(&e).map_err(|_| LayerError::Damaged)?)
        } else {
            None
        };
        let mut done = 0usize;
        while done < n {
            let at = offset + done as u64;
            let k = u32::try_from(at / PAGE).map_err(|_| LayerError::Damaged)?;
            let in_page = (at % PAGE) as usize;
            let take = (PAGE_US - in_page).min(n - done);
            let out = &mut buf[done..done + take];
            match self.page_of(row, k)? {
                Some(p) => out.copy_from_slice(&self.page(p)?[in_page..in_page + take]),
                None => {
                    out.fill(0);
                    if let Some(base) = base {
                        let valid = (row.base_len.min(base.len() as u64)).saturating_sub(at);
                        let from = take.min(valid as usize);
                        if from > 0 {
                            out[..from].copy_from_slice(&base[at as usize..at as usize + from]);
                        }
                    }
                }
            }
            done += take;
        }
        Ok(n)
    }

    fn read_at(&self, path: &[u8], offset: u64, buf: &mut [u8]) -> Result<usize, LayerError> {
        match self.visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Layer(r) => self.read_row(&r, offset, buf),
            Visible::Image(e) => {
                if e.kind() != Kind::File {
                    return Err(LayerError::NotAFile);
                }
                self.image
                    .read_at(&e, offset, buf)
                    .map_err(|_| LayerError::Damaged)
            }
        }
    }

    /// The image's own bytes for the file `path` shows, when every byte it shows is still theirs:
    /// a path the layer has no row for, or a row that only copied it up (a new mode or time)
    /// with no page written and its size unchanged. `None` when the layer holds bytes of its own.
    fn find_image_bytes(&self, path: &[u8]) -> Result<Option<&'a [u8]>, LayerError> {
        let content = |number: Number| -> Result<&'a [u8], LayerError> {
            let e = self.image.entry(number).map_err(|_| LayerError::Damaged)?;
            self.image.content(&e).map_err(|_| LayerError::Damaged)
        };
        match self.visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Image(e) if e.kind() == Kind::File => Ok(Some(
                self.image.content(&e).map_err(|_| LayerError::Damaged)?,
            )),
            Visible::Layer(r) if r.kind == Kind::File => {
                let untouched = r.flags & (F_BASE | F_SMALL) == F_BASE
                    && r.first_extent == NONE
                    && r.size == r.base_len;
                if !untouched {
                    return Ok(None);
                }
                let base = content(r.base_number)?;
                Ok((base.len() as u64 == r.size).then_some(base))
            }
            _ => Err(LayerError::NotAFile),
        }
    }

    fn read_link(&self, path: &[u8]) -> Result<&'b [u8], LayerError>
    where
        'a: 'b,
    {
        match self.visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Layer(r) if r.kind == Kind::Symlink => self.small(&r),
            Visible::Image(e) if e.kind() == Kind::Symlink => {
                self.image.link_target(&e).map_err(|_| LayerError::Damaged)
            }
            _ => Err(LayerError::NotASymlink),
        }
    }

    /// Calls `f` with each visible entry of the folder `path`: the image's entries, as the layer
    /// left them, then the layer's own. Only this folder's rows are visited (ADR k7qa).
    fn list(&self, path: &[u8], f: &mut dyn FnMut(&[u8], Stat)) -> Result<(), LayerError> {
        let image_folder = match self.visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Layer(r) if r.kind != Kind::Folder => return Err(LayerError::NotAFolder),
            Visible::Image(e) if e.kind() != Kind::Folder => return Err(LayerError::NotAFolder),
            _ => match self.image.find(path) {
                Ok(Some(e)) if e.kind() == Kind::Folder => Some(e),
                _ => None,
            },
        };
        let touched = self.folder_head(path)?.is_some();
        if let Some(folder) = &image_folder {
            for c in self.image.list(folder).map_err(|_| LayerError::Damaged)? {
                let c = c.map_err(|_| LayerError::Damaged)?;
                // An entry the layer touched has a row in this folder's chain.
                let row = if touched {
                    self.find_row(c.path())?
                } else {
                    None
                };
                match row {
                    Some(r) if r.whiteout() => {}
                    Some(r) => f(c.name(), r.stat()),
                    None => f(c.name(), image_stat(&c)),
                }
            }
        }
        if !touched {
            return Ok(());
        }
        self.folder_rows(path, &mut |r| {
            if r.whiteout() {
                return Ok(());
            }
            let in_image = image_folder
                .as_ref()
                .map(|folder| self.image.find_child(folder, name_of(r.path)))
                .transpose()
                .map_err(|_| LayerError::Damaged)?
                .flatten()
                .is_some();
            if !in_image {
                f(name_of(r.path), r.stat());
            }
            Ok(())
        })
    }

    fn change_of(&self, row: &Row<'b>) -> Result<Option<Change<'b>>, LayerError> {
        if row.whiteout() {
            let was = self.image.find(row.path).map_err(|_| LayerError::Damaged)?;
            return Ok(was.is_some().then_some(Change::Removed));
        }
        Ok(Some(match row.kind {
            Kind::Folder => Change::Folder {
                mode: row.mode,
                modified: row.time,
            },
            Kind::File => Change::File {
                mode: row.mode,
                size: row.size,
                modified: row.time,
            },
            Kind::Symlink => Change::Symlink {
                target: self.small(row)?,
                modified: row.time,
            },
            kind @ (Kind::Fifo | Kind::Socket) => Change::Node {
                kind,
                mode: row.mode,
                modified: row.time,
            },
        }))
    }
}

/// A layer read from its bytes: the changeset of a layer a program wrote. Every reference is
/// checked; damage is [`LayerError::Damaged`], never a panic.
pub struct LayerView<'b, 'i, 'a> {
    bytes: Bytes<'b, 'i, 'a>,
}

impl<'b, 'i, 'a: 'b> LayerView<'b, 'i, 'a> {
    /// Reads the header of a layer over `image`, from memory or from its file.
    pub fn open(
        bytes: &'b [u8],
        image: &'i Image<'a>,
    ) -> Result<LayerView<'b, 'i, 'a>, LayerError> {
        Ok(LayerView {
            bytes: Bytes::open(bytes, image)?,
        })
    }

    /// Checks every row, path, index slot, folder chain and extent, once.
    pub fn verify(&self) -> Result<(), LayerError> {
        let b = &self.bytes;
        // Every row is in exactly one folder chain: each slot is the one its folder finds, each
        // chain holds only that folder's rows and no loop, and the chains hold every row. Chains
        // of different folders share no row, so visiting as many rows as there are visits each.
        let mut visited = 0u32;
        for slot in 0..b.lay.slots {
            let head = get32(b.b, b.tables + b.lay.folders_off + slot * 4)?;
            if head == 0 {
                continue;
            }
            let row = b.row(head - 1)?;
            let folder = parent_of(row.path);
            if b.folder_slot(folder)?.0 != slot {
                return Err(LayerError::Damaged);
            }
            b.folder_rows(folder, &mut |_| {
                visited += 1;
                if visited > b.rows() {
                    Err(LayerError::Damaged)
                } else {
                    Ok(())
                }
            })?;
        }
        if visited != b.rows() {
            return Err(LayerError::Damaged);
        }
        for at in 0..b.rows() {
            let r = b.row(at)?;
            match b.find_row(r.path)? {
                Some(found) if found.at == at => {}
                _ => return Err(LayerError::Damaged),
            }
            let parent = parent_of(r.path);
            if !r.whiteout() && !parent.is_empty() {
                match b.stat(parent) {
                    Ok(s) if s.kind == Kind::Folder => {}
                    _ => return Err(LayerError::Damaged),
                }
            }
            if r.kind == Kind::File && r.flags & F_SMALL == 0 {
                let mut x = r.first_extent;
                let mut steps = 0;
                while x != NONE {
                    if x >= b.h32(L_EXTENTS_USED) || steps > b.lay.capacity.extents {
                        return Err(LayerError::Damaged);
                    }
                    let e = b.tables + b.lay.extents_off + u64::from(x) * EXTENT_LEN;
                    let page = get32(b.b, e + X_PAGE as u64)?;
                    let count = get32(b.b, e + X_COUNT as u64)?;
                    if u64::from(page) + u64::from(count) > u64::from(b.data_used()) || count == 0 {
                        return Err(LayerError::Damaged);
                    }
                    x = get32(b.b, e + X_NEXT as u64)?;
                    steps += 1;
                }
            }
            if r.kind == Kind::Symlink && r.flags & F_SMALL == 0 && !r.whiteout() {
                return Err(LayerError::Damaged);
            }
            if r.flags & F_BASE != 0 {
                let e = b
                    .image
                    .entry(r.base_number)
                    .map_err(|_| LayerError::Damaged)?;
                if e.kind() != Kind::File {
                    return Err(LayerError::Damaged);
                }
            }
        }
        Ok(())
    }

    /// Calls `f` with each change against the image, in the order the layer recorded the paths.
    pub fn changes(&self, f: &mut dyn FnMut(&'b [u8], Change<'b>)) -> Result<(), LayerError> {
        for at in 0..self.bytes.rows() {
            let r = self.bytes.row(at)?;
            if let Some(c) = self.bytes.change_of(&r)? {
                f(r.path, c);
            }
        }
        Ok(())
    }

    /// What `path` is through the layer.
    pub fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        self.bytes.stat(path)
    }

    /// Reads a file's bytes through the layer.
    pub fn read_at(&self, path: &[u8], offset: u64, buf: &mut [u8]) -> Result<usize, LayerError> {
        self.bytes.read_at(path, offset, buf)
    }

    /// The image's own bytes for the file `path` shows, when the layer has written none of
    /// them: the path is still the image's file, or only its mode or time changed. A caller may
    /// then use those bytes in place of a read, such as by mapping them; `None` when the layer
    /// holds bytes of its own for the file (ADR w5ne).
    pub fn find_image_bytes(&self, path: &[u8]) -> Result<Option<&'a [u8]>, LayerError> {
        self.bytes.find_image_bytes(path)
    }

    /// A symlink's target through the layer.
    pub fn read_link(&self, path: &[u8]) -> Result<&'b [u8], LayerError> {
        self.bytes.read_link(path)
    }

    /// Calls `f` with each visible entry of a folder.
    pub fn list(&self, path: &[u8], f: &mut dyn FnMut(&[u8], Stat)) -> Result<(), LayerError> {
        self.bytes.list(path, f)
    }

    /// Where the layer's regions lie.
    pub fn layout(&self) -> LayerLayout {
        self.bytes.lay
    }

    /// The layer's generation: how many times its file was flushed.
    pub fn generation(&self) -> u64 {
        u64_at(self.bytes.b, L_GENERATION)
    }
}

/// A layer being written over an image, in memory the caller gives.
pub struct Layer<'m, 'i, 'a> {
    mem: &'m mut [u8],
    image: &'i Image<'a>,
    lay: LayerLayout,
    budget: u32,
    key: [u8; 16],
}

impl<'m, 'i, 'a> Layer<'m, 'i, 'a> {
    /// Starts an empty layer over `image` in `mem`, which holds at least
    /// [`LayerLayout::total`] bytes. At most `budget` data pages are kept in memory before a
    /// write asks for a spill.
    pub fn new(
        mem: &'m mut [u8],
        image: &'i Image<'a>,
        capacity: Capacity,
        budget: u32,
    ) -> Result<Layer<'m, 'i, 'a>, LayerError> {
        let lay = LayerLayout::new(capacity).ok_or(LayerError::TooSmall)?;
        if (mem.len() as u64) < lay.total {
            return Err(LayerError::TooSmall);
        }
        mem[..lay.data_off as usize].fill(0);
        mem[..8].copy_from_slice(&LAYER_MAGIC);
        put32(mem, L_VERSION as u64, LAYER_VERSION);
        mem[L_ROOT..L_ROOT + 32].copy_from_slice(&image.digest());
        put32(mem, L_ENTRIES as u64, capacity.entries);
        put32(mem, L_PATHS as u64, capacity.path_bytes);
        put32(mem, L_EXTENTS as u64, capacity.extents);
        put32(mem, L_DATA_PAGES as u64, capacity.data_pages);
        put32(mem, L_SHARED_PAGE as u64, NONE);
        put32(mem, L_NEXT_NUMBER as u64, image.number_space());
        put64(mem, L_TABLES_AT as u64, PAGE);
        let mut key = [0u8; 16];
        key.copy_from_slice(&image.digest()[..16]);
        Ok(Layer {
            mem,
            image,
            lay,
            budget: budget.max(1),
            key,
        })
    }

    /// Takes up a layer already in `mem`, as a guest does after a restart. Its header and
    /// tables are checked first.
    pub fn resume(
        mem: &'m mut [u8],
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<Layer<'m, 'i, 'a>, LayerError> {
        let lay = {
            let view = LayerView::open(mem, image)?;
            view.verify()?;
            view.bytes.lay
        };
        if u64_at(mem, L_TABLES_AT) != PAGE {
            return Err(LayerError::Damaged);
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&image.digest()[..16]);
        Ok(Layer {
            mem,
            image,
            lay,
            budget: budget.max(1),
            key,
        })
    }

    /// Takes up a layer read back from its file, to go on writing it: `mem` holds the file's
    /// header page at its start, the tables of the slot the header names at page 1, and the data
    /// pages at their offsets (or the caller maps them there before it reads a file through the
    /// layer). Every row, path and extent is checked first, as for [`Layer::resume`]. A flush
    /// left every data page spilled, so none is written again in place, and a write goes on as
    /// after a flush in the process that wrote the file.
    pub fn resume_file(
        mem: &'m mut [u8],
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<Layer<'m, 'i, 'a>, LayerError> {
        let header = FileHeader::read(mem, image)?;
        if (mem.len() as u64) < header.layout.total {
            return Err(LayerError::TooSmall);
        }
        if u32_at(mem, L_SPILLED) != header.data_pages {
            return Err(LayerError::Damaged);
        }
        put64(mem, L_TABLES_AT as u64, PAGE);
        Layer::resume(mem, image, budget)
    }

    /// Takes up a layer this process keeps in `mem`, checking only its header, in time that does
    /// not grow with the layer. For memory only carboy writes; every read is still checked.
    pub fn reopen(
        mem: &'m mut [u8],
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<Layer<'m, 'i, 'a>, LayerError> {
        let lay = Bytes::open(mem, image)?.lay;
        if u64_at(mem, L_TABLES_AT) != PAGE {
            return Err(LayerError::Damaged);
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&image.digest()[..16]);
        Ok(Layer {
            mem,
            image,
            lay,
            budget: budget.max(1),
            key,
        })
    }

    fn bytes(&self) -> Bytes<'_, 'i, 'a> {
        Bytes {
            b: self.mem,
            image: self.image,
            lay: self.lay,
            tables: PAGE,
            key: self.key,
        }
    }

    /// The layer as a reader sees it.
    pub fn view(&self) -> LayerView<'_, 'i, 'a> {
        LayerView {
            bytes: self.bytes(),
        }
    }

    /// The layout of the layer's memory and file.
    pub fn layout(&self) -> LayerLayout {
        self.lay
    }

    /// The layer's bytes: what a flush writes.
    pub fn bytes_of(&self) -> &[u8] {
        &self.mem[..self.lay.total as usize]
    }

    fn h(&self, at: usize) -> u32 {
        u32_at(self.mem, at)
    }

    fn set(&mut self, at: usize, v: u32) {
        put32(self.mem, at as u64, v);
    }

    /// The data pages written so far, and the first that is not spilled.
    pub fn data_pages(&self) -> (u32, u32) {
        (self.h(L_DATA_USED), self.h(L_SPILLED))
    }

    /// The data pages below this one are never written again in place: they are spilled, or a
    /// checkpoint points to them.
    fn fixed_below(&self) -> u32 {
        self.h(L_SPILLED).max(self.h(L_FROZEN))
    }

    /// The bytes [`Layer::checkpoint`] needs: the header's counts, the rows and paths used, the
    /// whole path index, and the extents used. The folder index is not copied: a rewind rebuilds
    /// it from the rows (ADR k7qa).
    pub fn checkpoint_len(&self) -> usize {
        CP_HEADER
            + self.h(L_ROWS) as usize * ROW_LEN as usize
            + self.h(L_PATHS_USED) as usize
            + self.lay.slots as usize * 4
            + self.h(L_EXTENTS_USED) as usize * EXTENT_LEN as usize
    }

    /// Copies the layer's index into `into`, which holds at least [`Layer::checkpoint_len`]
    /// bytes, and gives the bytes used. Data pages are shared: from now on the pages written so
    /// far are never written again in place, so a rewind finds them as they are.
    pub fn checkpoint(&mut self, into: &mut [u8]) -> Result<usize, LayerError> {
        let len = self.checkpoint_len();
        let out = into.get_mut(..len).ok_or(LayerError::TooSmall)?;
        let used = self.h(L_DATA_USED);
        self.set(L_FROZEN, used);
        out[..8].copy_from_slice(&CP_MAGIC);
        out[8..40].copy_from_slice(&self.image.digest());
        let counts = [
            self.h(L_ROWS),
            self.h(L_PATHS_USED),
            self.h(L_EXTENTS_USED),
            self.h(L_NEXT_NUMBER),
            used,
        ];
        for (i, c) in counts.iter().enumerate() {
            put32(out, 40 + i as u64 * 4, *c);
        }
        let mut at = CP_HEADER;
        for (off, n) in self.cp_regions(counts[0], counts[1], counts[2]) {
            let from = (PAGE + off) as usize;
            out[at..at + n].copy_from_slice(&self.mem[from..from + n]);
            at += n;
        }
        let sum = sip::hash(&self.key, &[&out[..CP_SUM], &out[CP_HEADER..len]]);
        put64(out, CP_SUM as u64, sum);
        Ok(len)
    }

    fn cp_regions(&self, rows: u32, paths: u32, extents: u32) -> [(u64, usize); 4] {
        [
            (self.lay.rows_off, rows as usize * ROW_LEN as usize),
            (self.lay.paths_off, paths as usize),
            (self.lay.index_off, self.lay.slots as usize * 4),
            (self.lay.extents_off, extents as usize * EXTENT_LEN as usize),
        ]
    }

    /// The parts of the tables that hold what the layer uses, as (offset from the start of the
    /// tables, length): the rows and path bytes used, both indexes whole, and the extents used. A
    /// flush writes these and nothing else, so its cost follows the layer's use, not its capacity;
    /// a reader never reads past what the header counts as used.
    pub fn used_tables(&self) -> [(u64, usize); 5] {
        used_regions(
            &self.lay,
            self.h(L_ROWS),
            self.h(L_PATHS_USED),
            self.h(L_EXTENTS_USED),
        )
    }

    /// Restores the index a checkpoint copied: the layer is again what it was then. Pages
    /// written since stay in the layer, unused, so any checkpoint of this layer, earlier or later,
    /// can be restored. A checkpoint that is not this layer's, or damaged, is refused, and then
    /// nothing changes.
    pub fn rewind(&mut self, from: &[u8]) -> Result<(), LayerError> {
        let head = from.get(..CP_HEADER).ok_or(LayerError::NotALayer)?;
        if head[..8] != CP_MAGIC || head[8..40] != self.image.digest() {
            return Err(LayerError::NotALayer);
        }
        let c = |i: usize| u32_at(head, 40 + i * 4);
        let (rows, paths, extents, next, used) = (c(0), c(1), c(2), c(3), c(4));
        let cap = self.lay.capacity;
        if rows > cap.entries
            || paths > cap.path_bytes
            || extents > cap.extents
            || used > self.h(L_DATA_USED)
            || used > self.h(L_FROZEN)
            || next < self.image.number_space()
        {
            return Err(LayerError::Damaged);
        }
        let regions = self.cp_regions(rows, paths, extents);
        let need = CP_HEADER + regions.iter().map(|r| r.1).sum::<usize>();
        if from.len() < need {
            return Err(LayerError::Damaged);
        }
        let sum = sip::hash(&self.key, &[&from[..CP_SUM], &from[CP_HEADER..need]]);
        if u64_at(from, CP_SUM) != sum {
            return Err(LayerError::Damaged);
        }
        let mut at = CP_HEADER;
        for (off, n) in regions {
            let to = (PAGE + off) as usize;
            self.mem[to..to + n].copy_from_slice(&from[at..at + n]);
            at += n;
        }
        self.set(L_ROWS, rows);
        self.set(L_PATHS_USED, paths);
        self.set(L_EXTENTS_USED, extents);
        // A number given after the checkpoint is not given again.
        self.set(L_NEXT_NUMBER, next.max(self.h(L_NEXT_NUMBER)));
        self.set(L_SHARED_PAGE, NONE);
        self.set(L_SHARED_USED, 0);
        self.rebuild_folders()
    }

    /// Rebuilds the folder index from the rows, which a rewind has restored: each folder's head is
    /// its newest row, which is the last of its rows in row order, since a row is only ever
    /// appended. Each row's own link is kept as it was made (ADR k7qa).
    fn rebuild_folders(&mut self) -> Result<(), LayerError> {
        let base = (PAGE + self.lay.folders_off) as usize;
        let len = self.lay.slots as usize * 4;
        self.mem[base..base + len].fill(0);
        for at in 0..self.h(L_ROWS) {
            let slot = {
                let bytes = self.bytes();
                bytes.folder_slot(parent_of(bytes.row(at)?.path))?.0
            };
            put32(self.mem, PAGE + self.lay.folders_off + slot * 4, at + 1);
        }
        Ok(())
    }

    /// Records that data pages `first..first + count` were written to the layer's file at their
    /// offsets. They are never written again in place.
    pub fn spilled(&mut self, first: u32, count: u32) -> Result<(), LayerError> {
        let (used, spilled) = self.data_pages();
        if first != spilled || first.checked_add(count).is_none_or(|end| end > used) {
            return Err(LayerError::Damaged);
        }
        self.set(L_SPILLED, first + count);
        Ok(())
    }

    /// Records a flush of the layer's file; a reader of the file reports it.
    pub fn set_generation(&mut self, generation: u64) {
        put64(self.mem, L_GENERATION as u64, generation);
    }

    /// The header page as a flush writes it to the file: the same, with the tables at `tables_at`
    /// (the file's slot written by that flush).
    pub fn file_header(&self, tables_at: u64) -> [u8; PAGE_US] {
        let mut page = [0u8; PAGE_US];
        page.copy_from_slice(&self.mem[..PAGE_US]);
        put64(&mut page, L_TABLES_AT as u64, tables_at);
        page
    }

    /// Makes room for `pages` new data pages and `extents` new extents, or says why not. Nothing
    /// is changed, so the operation can be tried again after a spill.
    fn room(&self, pages: u32, extents: u32) -> Result<(), LayerError> {
        let (used, spilled) = self.data_pages();
        let c = self.lay.capacity;
        if u64::from(used) + u64::from(pages) > u64::from(c.data_pages)
            || u64::from(self.h(L_EXTENTS_USED)) + u64::from(extents) > u64::from(c.extents)
        {
            return Err(LayerError::Full);
        }
        let resident = used - spilled;
        if resident > 0 && resident + pages > self.budget {
            return Err(LayerError::NeedsSpill {
                first: spilled,
                count: resident,
            });
        }
        Ok(())
    }

    fn new_page(&mut self) -> u32 {
        let p = self.h(L_DATA_USED);
        self.set(L_DATA_USED, p + 1);
        let at = (self.lay.data_off + u64::from(p) * PAGE) as usize;
        self.mem[at..at + PAGE_US].fill(0);
        p
    }

    fn page_mut(&mut self, p: u32) -> &mut [u8] {
        let at = (self.lay.data_off + u64::from(p) * PAGE) as usize;
        &mut self.mem[at..at + PAGE_US]
    }

    fn row_at(&self, at: u32) -> u64 {
        PAGE + self.lay.rows_off + u64::from(at) * ROW_LEN
    }

    fn row_set32(&mut self, row: u32, field: usize, v: u32) {
        let at = self.row_at(row) + field as u64;
        put32(self.mem, at, v);
    }

    fn row_set64(&mut self, row: u32, field: usize, v: u64) {
        let at = self.row_at(row) + field as u64;
        put64(self.mem, at, v);
    }

    fn row_set16(&mut self, row: u32, field: usize, v: u32) {
        let at = self.row_at(row) + field as u64;
        put16(self.mem, at, v);
    }

    fn set_time_of(&mut self, row: u32, time: i64) {
        self.row_set64(row, R_TIME, time as u64);
    }

    fn row_flags(&mut self, row: u32, flags: u8) {
        let at = (self.row_at(row) as usize) + R_FLAGS;
        self.mem[at] = flags;
    }

    fn check_new_row(&self, path: &[u8]) -> Result<(), LayerError> {
        let c = self.lay.capacity;
        if self.h(L_ROWS) >= c.entries
            || u64::from(self.h(L_PATHS_USED)) + path.len() as u64 > u64::from(c.path_bytes)
        {
            return Err(LayerError::Full);
        }
        Ok(())
    }

    /// The row of `path`, made if there is none: blank, as a whiteout.
    fn row_for(&mut self, path: &[u8], number: Number) -> Result<u32, LayerError> {
        if let Some(r) = self.bytes().find_row(path)? {
            return Ok(r.at);
        }
        self.check_new_row(path)?;
        let at = self.h(L_ROWS);
        let off = self.h(L_PATHS_USED);
        let p = (PAGE + self.lay.paths_off + u64::from(off)) as usize;
        self.mem[p..p + path.len()].copy_from_slice(path);
        self.set(L_PATHS_USED, off + path.len() as u32);
        self.set(L_ROWS, at + 1);
        let r = self.row_at(at) as usize;
        self.mem[r..r + ROW_LEN as usize].fill(0);
        self.row_set32(at, R_NUMBER, number);
        self.mem[r + R_KIND] = Kind::File.to_byte();
        self.mem[r + R_FLAGS] = F_WHITEOUT;
        self.row_set32(at, R_PATH_OFF, off);
        self.row_set32(at, R_PATH_LEN, path.len() as u32);
        self.row_set32(at, R_FIRST_EXTENT, NONE);
        let mask = self.lay.slots - 1;
        let mut slot = sip::hash(&self.key, &[path]) & mask;
        loop {
            let s = PAGE + self.lay.index_off + slot * 4;
            if u32_at(self.mem, s as usize) == 0 {
                put32(self.mem, s, at + 1);
                break;
            }
            slot = (slot + 1) & mask;
        }
        // The row becomes the head of its folder's rows.
        let (fslot, head) = self.bytes().folder_slot(parent_of(path))?;
        self.row_set32(at, R_NEXT, head.map_or(0, |h| h.at + 1));
        put32(self.mem, PAGE + self.lay.folders_off + fslot * 4, at + 1);
        Ok(at)
    }

    fn fresh_number(&mut self) -> Result<Number, LayerError> {
        let n = self.h(L_NEXT_NUMBER);
        if n == NONE - 1 {
            return Err(LayerError::Full);
        }
        self.set(L_NEXT_NUMBER, n + 1);
        Ok(n)
    }

    /// Sets a row to a live entry of `kind`, with no data, at `time`. Its path and its place in
    /// its folder's rows stay.
    fn make_live(&mut self, row: u32, kind: Kind, mode: u32, number: Number, time: i64) {
        let r = self.row_at(row) as usize;
        self.mem[r + R_KIND] = kind.to_byte();
        self.mem[r + R_FLAGS] = 0;
        self.row_set32(row, R_NUMBER, number);
        self.row_set32(row, R_MODE, mode & 0o7777);
        self.row_set32(row, R_FIRST_EXTENT, NONE);
        self.row_set64(row, R_SIZE, 0);
        self.row_set64(row, R_BASE_LEN, 0);
        self.row_set32(row, R_BASE_NUMBER, 0);
        self.row_set32(row, R_SMALL_PAGE, 0);
        self.row_set16(row, R_SMALL_OFF, 0);
        self.row_set16(row, R_SMALL_CAP, 0);
        self.set_time_of(row, time);
    }

    fn parent_is_folder(&self, path: &[u8]) -> Result<(), LayerError> {
        if !valid_path(path) {
            return Err(LayerError::BadName);
        }
        let parent = parent_of(path);
        match self.bytes().stat(parent) {
            Ok(s) if s.kind == Kind::Folder => Ok(()),
            Ok(_) => Err(LayerError::NotAFolder),
            Err(e) => Err(e),
        }
    }

    fn create(&mut self, path: &[u8], kind: Kind, mode: u32, time: i64) -> Result<u32, LayerError> {
        self.parent_is_folder(path)?;
        if self.bytes().visible(path)?.is_some() {
            return Err(LayerError::Exists);
        }
        if self.bytes().find_row(path)?.is_none() {
            self.check_new_row(path)?;
        }
        let number = self.fresh_number()?;
        let row = self.row_for(path, number)?;
        self.make_live(row, kind, mode, number, time);
        Ok(row)
    }

    /// Makes an empty file, modified at `time` (nanoseconds since the Unix epoch).
    pub fn create_file(&mut self, path: &[u8], mode: u32, time: i64) -> Result<(), LayerError> {
        self.create(path, Kind::File, mode, time).map(|_| ())
    }

    /// Makes a folder, modified at `time`.
    pub fn mkdir(&mut self, path: &[u8], mode: u32, time: i64) -> Result<(), LayerError> {
        self.create(path, Kind::Folder, mode, time).map(|_| ())
    }

    /// Makes a FIFO, a node with no data, modified at `time`.
    pub fn make_fifo(&mut self, path: &[u8], mode: u32, time: i64) -> Result<(), LayerError> {
        self.create(path, Kind::Fifo, mode, time).map(|_| ())
    }

    /// Makes a socket's node, with no data, modified at `time`. What listens on it is the
    /// caller's.
    pub fn make_socket(&mut self, path: &[u8], mode: u32, time: i64) -> Result<(), LayerError> {
        self.create(path, Kind::Socket, mode, time).map(|_| ())
    }

    /// Makes a symlink to `target`, modified at `time`.
    pub fn symlink(&mut self, path: &[u8], target: &[u8], time: i64) -> Result<(), LayerError> {
        if target.is_empty() || target.len() >= PAGE_US {
            return Err(LayerError::BadName);
        }
        self.parent_is_folder(path)?;
        if self.bytes().visible(path)?.is_some() {
            return Err(LayerError::Exists);
        }
        self.room(1, 0)?;
        let row = self.create(path, Kind::Symlink, 0o777, time)?;
        self.small_write(row, 0, target, target.len() as u64)?;
        Ok(())
    }

    /// Copies the visible entry at `path` into the layer, if it is the image's, with the image's
    /// time, and gives its row.
    fn copy_up(&mut self, path: &[u8]) -> Result<u32, LayerError> {
        if !valid_path(path) {
            return Err(LayerError::BadName);
        }
        match self.bytes().visible(path)?.ok_or(LayerError::NotFound)? {
            Visible::Layer(r) => Ok(r.at),
            Visible::Image(e) => {
                let (kind, mode, size, number) = (e.kind(), e.mode(), e.size(), e.number());
                let time = time_of(&e);
                let target_len = if kind == Kind::Symlink { size } else { 0 };
                if kind == Kind::Symlink {
                    self.room(1, 0)?;
                }
                self.check_new_row(path)?;
                let row = self.row_for(path, number)?;
                self.make_live(row, kind, mode, number, time);
                match kind {
                    Kind::File => {
                        self.row_flags(row, F_BASE);
                        self.row_set64(row, R_SIZE, size);
                        self.row_set64(row, R_BASE_LEN, size);
                        self.row_set32(row, R_BASE_NUMBER, number);
                    }
                    Kind::Symlink => {
                        let t: &'a [u8] = self
                            .image
                            .link_target(&e)
                            .map_err(|_| LayerError::Damaged)?;
                        if t.len() as u64 != target_len || t.len() >= PAGE_US {
                            return Err(LayerError::Damaged);
                        }
                        self.small_write(row, 0, t, target_len)?;
                    }
                    Kind::Folder | Kind::Fifo | Kind::Socket => {}
                }
                Ok(row)
            }
        }
    }

    /// Sets the permission bits of `path`, at `time`.
    pub fn chmod(&mut self, path: &[u8], mode: u32, time: i64) -> Result<(), LayerError> {
        let row = self.copy_up(path)?;
        self.row_set32(row, R_MODE, mode & 0o7777);
        self.set_time_of(row, time);
        Ok(())
    }

    /// Sets the modification time of `path` to `time`, as `utimensat` does (ADR k7qa).
    pub fn set_time(&mut self, path: &[u8], time: i64) -> Result<(), LayerError> {
        if self.bytes().find_row(path)?.is_none() {
            self.room(1, 0)?;
        }
        let row = self.copy_up(path)?;
        self.set_time_of(row, time);
        Ok(())
    }

    /// A row's fields, without its path, so the layer can be changed while they are held.
    fn live_row(&self, row: u32) -> Result<Row<'static>, LayerError> {
        let r = self.bytes().row(row)?;
        Ok(Row { path: &[], ..r })
    }

    /// Writes `data` into a small row's slot, moving it to a larger slot, or to a fresh one when
    /// its page is spilled, and sets the size to `size`.
    fn small_write(
        &mut self,
        row: u32,
        offset: u64,
        data: &[u8],
        size: u64,
    ) -> Result<(), LayerError> {
        let r = self.live_row(row)?;
        let spilled = self.fixed_below();
        let has_slot = r.flags & F_SMALL != 0;
        let fits = has_slot && size <= u64::from(r.small_cap) && r.small_page >= spilled;
        let (page, off) = if fits {
            (r.small_page, r.small_off)
        } else {
            let cap = (size as u32)
                .max(SMALL_MIN)
                .next_power_of_two()
                .min(PAGE as u32);
            let mut shared = self.h(L_SHARED_PAGE);
            let mut used = self.h(L_SHARED_USED);
            if shared == NONE || shared < spilled || used + cap > PAGE as u32 {
                self.room(1, 0)?;
                shared = self.new_page();
                used = 0;
            }
            // Move what the file held to the new slot, within the layer's memory.
            let keep = if has_slot {
                r.size.min(size) as usize
            } else {
                0
            };
            if keep > 0 {
                let from = (self.lay.data_off
                    + u64::from(r.small_page) * PAGE
                    + u64::from(r.small_off)) as usize;
                let to = (self.lay.data_off + u64::from(shared) * PAGE + u64::from(used)) as usize;
                self.mem.copy_within(from..from + keep, to);
            }
            self.set(L_SHARED_PAGE, shared);
            self.set(L_SHARED_USED, used + cap);
            self.row_flags(row, (r.flags | F_SMALL) & !F_BASE);
            self.row_set32(row, R_SMALL_PAGE, shared);
            self.row_set16(row, R_SMALL_OFF, used);
            self.row_set16(row, R_SMALL_CAP, cap);
            (shared, used)
        };
        let page = self.page_mut(page);
        let base = off as usize;
        let old_size = if fits { r.size } else { r.size.min(size) };
        // Bytes between the old end and the write are zeros.
        if offset > old_size {
            page[base + old_size as usize..base + offset as usize].fill(0);
        }
        page[base + offset as usize..base + offset as usize + data.len()].copy_from_slice(data);
        if size > old_size.max(offset + data.len() as u64) {
            page[base + (old_size.max(offset + data.len() as u64)) as usize..base + size as usize]
                .fill(0);
        }
        self.row_set64(row, R_SIZE, size);
        Ok(())
    }

    /// A file page `k` of `row`, writable: in place when its layer page is in memory, or on a new
    /// page filled with what the file held there.
    fn writable_page(&mut self, row: u32, k: u32) -> Result<u32, LayerError> {
        let r = self.live_row(row)?;
        let spilled = self.fixed_below();
        let found = self.bytes().page_of(&r, k)?;
        if let Some(p) = found
            && p >= spilled
        {
            return Ok(p);
        }
        // A new page, holding what a read of that page gives now: the old layer page, or the
        // image's bytes below the base length, zeros elsewhere; nothing past the file's size.
        let start = u64::from(k) * PAGE;
        let valid = r.size.saturating_sub(start).min(PAGE) as usize;
        let base = if r.flags & F_BASE != 0 && found.is_none() {
            let e = self
                .image
                .entry(r.base_number)
                .map_err(|_| LayerError::Damaged)?;
            let content: &'a [u8] = self.image.content(&e).map_err(|_| LayerError::Damaged)?;
            let upto = (r.base_len.min(content.len() as u64)).saturating_sub(start);
            let n = (upto as usize).min(valid);
            Some((content, n))
        } else {
            None
        };
        let head = r.first_extent;
        let p = self.new_page();
        let to = (self.lay.data_off + u64::from(p) * PAGE) as usize;
        if let Some(old) = found {
            let from = (self.lay.data_off + u64::from(old) * PAGE) as usize;
            self.mem.copy_within(from..from + valid, to);
        } else if let Some((content, n)) = base.filter(|&(_, n)| n > 0) {
            self.mem[to..to + n].copy_from_slice(&content[start as usize..start as usize + n]);
        }
        // Extend the most recent extent when it ends just before, on the page before.
        if head != NONE {
            let at = PAGE + self.lay.extents_off + u64::from(head) * EXTENT_LEN;
            let fp = u32_at(self.mem, (at + X_FILE_PAGE as u64) as usize);
            let lp = u32_at(self.mem, (at + X_PAGE as u64) as usize);
            let count = u32_at(self.mem, (at + X_COUNT as u64) as usize);
            if fp + count == k && lp + count == p {
                put32(self.mem, at + X_COUNT as u64, count + 1);
                return Ok(p);
            }
        }
        let x = self.h(L_EXTENTS_USED);
        self.set(L_EXTENTS_USED, x + 1);
        let at = PAGE + self.lay.extents_off + u64::from(x) * EXTENT_LEN;
        put32(self.mem, at + X_FILE_PAGE as u64, k);
        put32(self.mem, at + X_PAGE as u64, p);
        put32(self.mem, at + X_COUNT as u64, 1);
        put32(self.mem, at + X_NEXT as u64, head);
        self.row_set32(row, R_FIRST_EXTENT, x);
        Ok(p)
    }

    /// Turns a small file into one of page extents.
    fn move_to_pages(&mut self, row: u32) -> Result<(), LayerError> {
        let r = self.live_row(row)?;
        let (flags, n, small_page, small_off) =
            (r.flags, r.size as usize, r.small_page, r.small_off);
        self.row_flags(row, flags & !F_SMALL);
        self.row_set32(row, R_FIRST_EXTENT, NONE);
        self.row_set64(row, R_SIZE, 0);
        if n > 0 {
            let p = self.writable_page(row, 0)?;
            let from =
                (self.lay.data_off + u64::from(small_page) * PAGE + u64::from(small_off)) as usize;
            let to = (self.lay.data_off + u64::from(p) * PAGE) as usize;
            self.mem.copy_within(from..from + n, to);
        }
        self.row_set64(row, R_SIZE, n as u64);
        Ok(())
    }

    /// Writes `data` at `offset` of the file `path`, copying up the pages it touches, at `time`.
    pub fn write(
        &mut self,
        path: &[u8],
        offset: u64,
        data: &[u8],
        time: i64,
    ) -> Result<(), LayerError> {
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(LayerError::Full)?;
        let s = self.bytes().stat(path)?;
        if s.kind != Kind::File {
            return Err(if s.kind == Kind::Folder {
                LayerError::IsAFolder
            } else {
                LayerError::NotAFile
            });
        }
        let new_size = end.max(s.size);
        let first = offset / PAGE;
        let last = if end == 0 { 0 } else { (end - 1) / PAGE };
        let touched = u32::try_from(last - first + 1).map_err(|_| LayerError::Full)?;
        // Room for every page touched, one more for a small slot, and an extent each.
        self.room(touched + 2, touched + 1)?;
        if self.bytes().find_row(path)?.is_none_or(|r| r.whiteout()) {
            self.check_new_row(path)?;
        }
        let row = self.copy_up(path)?;
        let r = self.live_row(row)?;
        let small_now = r.flags & F_SMALL != 0 || (r.flags & F_BASE == 0 && r.first_extent == NONE);
        if small_now && new_size < PAGE {
            if r.flags & F_SMALL == 0 {
                // A new, empty file: it takes a small slot now.
                self.small_write(row, 0, &[], 0)?;
            }
            self.small_write(row, offset, data, new_size)?;
            self.set_time_of(row, time);
            return Ok(());
        }
        if r.flags & F_SMALL != 0 {
            self.move_to_pages(row)?;
        }
        let mut done = 0usize;
        while done < data.len() {
            let at = offset + done as u64;
            let k = (at / PAGE) as u32;
            let in_page = (at % PAGE) as usize;
            let take = (PAGE_US - in_page).min(data.len() - done);
            let p = self.writable_page(row, k)?;
            self.page_mut(p)[in_page..in_page + take].copy_from_slice(&data[done..done + take]);
            done += take;
        }
        self.row_set64(row, R_SIZE, new_size);
        self.set_time_of(row, time);
        Ok(())
    }

    /// Sets the size of the file `path`, at `time`: bytes past it are dropped, and bytes added are
    /// zeros.
    pub fn truncate(&mut self, path: &[u8], len: u64, time: i64) -> Result<(), LayerError> {
        self.truncate_inner(path, len)?;
        let row = self.copy_up(path)?;
        self.set_time_of(row, time);
        Ok(())
    }

    fn truncate_inner(&mut self, path: &[u8], len: u64) -> Result<(), LayerError> {
        let s = self.bytes().stat(path)?;
        if s.kind != Kind::File {
            return Err(LayerError::NotAFile);
        }
        self.room(3, 2)?;
        if self.bytes().find_row(path)?.is_none() {
            self.check_new_row(path)?;
        }
        let row = self.copy_up(path)?;
        let r = self.live_row(row)?;
        if r.flags & F_SMALL != 0
            || (r.flags & F_BASE == 0 && r.first_extent == NONE && r.size == 0)
        {
            if len < PAGE {
                if r.flags & F_SMALL == 0 {
                    self.small_write(row, 0, &[], 0)?;
                }
                return self.small_write(row, len.min(r.size), &[], len);
            }
            if r.flags & F_SMALL != 0 {
                self.move_to_pages(row)?;
            }
            self.row_set64(row, R_SIZE, len);
            return Ok(());
        }
        if len < r.size {
            // Bytes the image held past the new end are no longer the file's.
            self.row_set64(row, R_BASE_LEN, r.base_len.min(len));
            self.drop_extents_from(row, len)?;
            // The rest of the page holding the new end becomes zeros.
            if !len.is_multiple_of(PAGE) {
                let k = (len / PAGE) as u32;
                let has = self.bytes().page_of(&self.live_row(row)?, k)?.is_some();
                if has {
                    let p = self.writable_page(row, k)?;
                    self.page_mut(p)[(len % PAGE) as usize..].fill(0);
                }
            }
        }
        self.row_set64(row, R_SIZE, len);
        Ok(())
    }

    /// Unlinks the extents of `row` that lie wholly at or past byte `len`, and shortens the one
    /// that crosses it.
    fn drop_extents_from(&mut self, row: u32, len: u64) -> Result<(), LayerError> {
        let keep_pages = len.div_ceil(PAGE);
        let r = self.live_row(row)?;
        let mut prev: Option<u64> = None;
        let mut x = r.first_extent;
        let mut steps = 0;
        while x != NONE && steps <= self.lay.capacity.extents {
            let at = PAGE + self.lay.extents_off + u64::from(x) * EXTENT_LEN;
            let fp = u64::from(u32_at(self.mem, (at + X_FILE_PAGE as u64) as usize));
            let count = u64::from(u32_at(self.mem, (at + X_COUNT as u64) as usize));
            let next = u32_at(self.mem, (at + X_NEXT as u64) as usize);
            if fp >= keep_pages {
                match prev {
                    Some(p) => put32(self.mem, p + X_NEXT as u64, next),
                    None => self.row_set32(row, R_FIRST_EXTENT, next),
                }
            } else {
                if fp + count > keep_pages {
                    put32(self.mem, at + X_COUNT as u64, (keep_pages - fp) as u32);
                }
                prev = Some(at);
            }
            x = next;
            steps += 1;
        }
        Ok(())
    }

    /// Removes the file, symlink or empty folder at `path`.
    pub fn remove(&mut self, path: &[u8]) -> Result<(), LayerError> {
        if !valid_path(path) {
            return Err(LayerError::BadName);
        }
        let s = self.bytes().stat(path)?;
        if s.kind == Kind::Folder {
            let mut any = false;
            self.bytes().list(path, &mut |_, _| any = true)?;
            if any {
                return Err(LayerError::NotEmpty);
            }
        }
        if self.bytes().find_row(path)?.is_none() {
            self.check_new_row(path)?;
        }
        let row = self.row_for(path, s.number)?;
        self.make_live(row, s.kind, 0, s.number, 0);
        self.row_flags(row, F_WHITEOUT);
        Ok(())
    }

    /// Renames `from` to `to`. A file or symlink replaces a file or symlink at `to`, and keeps its
    /// time, as `rename` does. A folder is renamed only when the layer made it: the image does not
    /// hold it, and nothing under it refers to the image; `to` must not exist, or be an empty
    /// folder (ADR k7qa). Any other folder is refused with
    /// [`LayerError::CrossDevice`], so a program copies it.
    pub fn rename(&mut self, from: &[u8], to: &[u8]) -> Result<(), LayerError> {
        if from == to {
            return self.bytes().stat(from).map(|_| ());
        }
        let s = self.bytes().stat(from)?;
        if s.kind == Kind::Folder {
            return self.rename_folder(from, to);
        }
        self.parent_is_folder(to)?;
        if let Ok(t) = self.bytes().stat(to)
            && t.kind == Kind::Folder
        {
            return Err(LayerError::IsAFolder);
        }
        let rows_needed = [from, to]
            .iter()
            .filter(|p| matches!(self.bytes().find_row(p), Ok(None)))
            .count() as u32;
        let c = self.lay.capacity;
        if self.h(L_ROWS) + rows_needed > c.entries
            || u64::from(self.h(L_PATHS_USED)) + (from.len() + to.len()) as u64
                > u64::from(c.path_bytes)
        {
            return Err(LayerError::Full);
        }
        self.room(1, 0)?;
        let src = self.copy_up(from)?;
        let dst = self.row_for(to, s.number)?;
        self.move_row(src, dst);
        Ok(())
    }

    /// Moves every field of row `src` but its path and its place in its folder's rows to row
    /// `dst`, and leaves `src` a whiteout holding no data.
    fn move_row(&mut self, src: u32, dst: u32) {
        let from = self.row_at(src) as usize;
        let mut raw = [0u8; ROW_LEN as usize];
        raw.copy_from_slice(&self.mem[from..from + ROW_LEN as usize]);
        let at = self.row_at(dst) as usize;
        let keep_off = u32_at(self.mem, at + R_PATH_OFF);
        let keep_len = u32_at(self.mem, at + R_PATH_LEN);
        let keep_next = u32_at(self.mem, at + R_NEXT);
        self.mem[at..at + ROW_LEN as usize].copy_from_slice(&raw);
        self.row_set32(dst, R_PATH_OFF, keep_off);
        self.row_set32(dst, R_PATH_LEN, keep_len);
        self.row_set32(dst, R_NEXT, keep_next);
        let kind = Kind::from_byte(raw[R_KIND]).unwrap_or(Kind::File);
        let number = u32_at(&raw, R_NUMBER);
        self.make_live(src, kind, 0, number, 0);
        self.row_flags(src, F_WHITEOUT);
    }

    /// Renames a folder the layer made, with everything under it: each row under it becomes the
    /// removal of a path the image does not hold, which the changeset leaves out, and each live
    /// row gets a row at its new path, with its number, data and time.
    fn rename_folder(&mut self, from: &[u8], to: &[u8]) -> Result<(), LayerError> {
        if to.len() > from.len() && to.starts_with(from) && to[from.len()] == b'/' {
            return Err(LayerError::IntoItself);
        }
        self.parent_is_folder(to)?;
        let under = |p: &[u8]| p.len() > from.len() && p.starts_with(from) && p[from.len()] == b'/';
        let image_holds = self
            .image
            .find(from)
            .map_err(|_| LayerError::Damaged)?
            .is_some();
        if image_holds {
            return Err(LayerError::CrossDevice);
        }
        match self.bytes().stat(to) {
            Ok(t) if t.kind != Kind::Folder => return Err(LayerError::NotAFolder),
            Ok(_) => {
                let mut any = false;
                self.bytes().list(to, &mut |_, _| any = true)?;
                if any {
                    return Err(LayerError::NotEmpty);
                }
            }
            Err(LayerError::NotFound) => {}
            Err(e) => return Err(e),
        }
        // What the move needs, checked before anything changes.
        let rows = self.h(L_ROWS);
        let space = self.image.number_space();
        let (mut new_rows, mut new_bytes) = (0u32, 0u64);
        for at in 0..rows {
            let r = self.bytes().row(at)?;
            if r.path != from && !under(r.path) {
                continue;
            }
            if r.whiteout() {
                continue;
            }
            if r.flags & F_BASE != 0 || r.number < space {
                return Err(LayerError::CrossDevice);
            }
            let tail = &r.path[from.len()..];
            let len = to.len() + tail.len();
            if len > PATH_MAX {
                return Err(LayerError::BadName);
            }
            let mut buf = [0u8; PATH_MAX];
            buf[..to.len()].copy_from_slice(to);
            buf[to.len()..len].copy_from_slice(tail);
            if self.bytes().find_row(&buf[..len])?.is_none() {
                new_rows += 1;
                new_bytes += len as u64;
            }
        }
        let c = self.lay.capacity;
        if u64::from(self.h(L_ROWS)) + u64::from(new_rows) > u64::from(c.entries)
            || u64::from(self.h(L_PATHS_USED)) + new_bytes > u64::from(c.path_bytes)
        {
            return Err(LayerError::Full);
        }
        // Rows are in the order they were made, so a folder's row comes before its entries'.
        for at in 0..rows {
            let (whiteout, len, buf) = {
                let r = self.bytes().row(at)?;
                if r.path != from && !under(r.path) {
                    continue;
                }
                let tail = &r.path[from.len()..];
                let len = to.len() + tail.len();
                let mut buf = [0u8; PATH_MAX];
                buf[..to.len()].copy_from_slice(to);
                buf[to.len()..len].copy_from_slice(tail);
                (r.whiteout(), len, buf)
            };
            if whiteout {
                continue;
            }
            let number = self.bytes().row(at)?.number;
            let dst = self.row_for(&buf[..len], number)?;
            self.move_row(at, dst);
        }
        Ok(())
    }

    /// What `path` is through the layer.
    pub fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        self.bytes().stat(path)
    }

    /// Reads a file's bytes through the layer.
    pub fn read_at(&self, path: &[u8], offset: u64, buf: &mut [u8]) -> Result<usize, LayerError> {
        self.bytes().read_at(path, offset, buf)
    }

    /// Calls `f` with each visible entry of a folder.
    pub fn list(&self, path: &[u8], f: &mut dyn FnMut(&[u8], Stat)) -> Result<(), LayerError> {
        self.bytes().list(path, f)
    }
}
