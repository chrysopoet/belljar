//! The image format, version 2 (ADRs 0005 and 0006): its constants and the layout every image has, which the
//! reader checks and the builder writes. All integers are little-endian; every position is an offset
//! from the start of the image, never an address.

use crate::error::{Error, Part};

/// The first eight bytes of every image.
pub const MAGIC: [u8; 8] = *b"POETVMIM";
/// The format version this poet-vm reads and writes.
pub const VERSION: u32 = 2;
/// The size of the header.
pub const HEADER_LEN: u64 = 256;
/// The size of the fixed image header in bytes.
pub const HEADER_SIZE: usize = HEADER_LEN as usize;
/// The size of one row of the entry table.
pub const ENTRY_LEN: u64 = 64;
/// The size of one digest in the digest table.
pub const DIGEST_LEN: u64 = 32;
/// The size of one row of the stat table: inode, change time.
pub const STAT_LEN: u64 = 24;
/// The entry flag of data held in the base image.
pub(crate) const FLAG_IN_BASE: u8 = 1;
/// The entry flag of data held in one of the image's shared images, named by the entry's
/// two bytes at [`E_SHARED`].
pub(crate) const FLAG_IN_SHARED: u8 = 2;
/// The most shared images one image can name: whole images whose files an image takes in place,
/// such as a root and the toolchains placed in it, so their bytes are not copied (ADR k7qa).
pub const MAX_SHARED: usize = 16;
/// The size of one row of the shared table: the shared image's root digest, its data length.
pub const SHARED_LEN: u64 = 40;
/// The size of one slot of the path index.
pub const SLOT_LEN: u64 = 8;
/// The host page, and the boundary of the data region and of every file of at least this size.
pub const PAGE: u64 = 16 * 1024;
/// A slot of the path index that holds no entry.
pub const EMPTY_SLOT: u64 = u64::MAX;
/// A row of the number table for an entry number no entry has.
pub const NO_ROW: u32 = u32::MAX;
/// The most entry numbers an image can hold; `u32::MAX` is kept for [`NO_ROW`].
pub const MAX_NUMBERS: u32 = u32::MAX - 1;
/// The most symlinks one resolution follows, as Linux's `MAXSYMLINKS`.
pub const MAX_LINKS: u32 = 40;

// Header fields.
pub(crate) const H_VERSION: usize = 8;
pub(crate) const H_FLAGS: usize = 12;
pub(crate) const H_COUNT: usize = 16;
pub(crate) const H_NUMBERS: usize = 20;
pub(crate) const H_PATHS_LEN: usize = 24;
pub(crate) const H_SLOTS: usize = 32;
pub(crate) const H_DATA_LEN: usize = 40;
pub(crate) const H_ROOT: usize = 48;
pub(crate) const H_KEY: usize = 80;
pub(crate) const H_BASE: usize = 96;
pub(crate) const H_BASE_DATA: usize = 128;
pub(crate) const H_SHARED: usize = 136;
pub(crate) const H_RESERVED: usize = 140;

// Entry fields.
pub(crate) const E_NUMBER: usize = 0;
pub(crate) const E_KIND: usize = 4;
pub(crate) const E_FLAGS: usize = 5;
pub(crate) const E_SHARED: usize = 6;
pub(crate) const E_MODE: usize = 8;
pub(crate) const E_PARENT: usize = 12;
pub(crate) const E_FIRST: usize = 16;
pub(crate) const E_COUNT: usize = 20;
pub(crate) const E_PATH_OFF: usize = 24;
pub(crate) const E_PATH_LEN: usize = 28;
pub(crate) const E_SIZE: usize = 32;
pub(crate) const E_DATA: usize = 40;
pub(crate) const E_MTIME_S: usize = 48;
pub(crate) const E_MTIME_NS: usize = 56;

/// The kind of an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A regular file.
    File,
    /// A folder.
    Folder,
    /// A symbolic link.
    Symlink,
    /// A named pipe (FIFO): a node with a mode and no data.
    Fifo,
    /// A socket's node: a mode and no data. What listens on it is not kept.
    Socket,
}

impl Kind {
    pub(crate) fn to_byte(self) -> u8 {
        match self {
            Kind::File => 1,
            Kind::Folder => 2,
            Kind::Symlink => 3,
            Kind::Fifo => 4,
            Kind::Socket => 5,
        }
    }

    /// A node: a FIFO or a socket's node, which holds a mode and no data.
    pub fn is_node(self) -> bool {
        matches!(self, Kind::Fifo | Kind::Socket)
    }

    pub(crate) fn from_byte(b: u8) -> Option<Kind> {
        match b {
            1 => Some(Kind::File),
            2 => Some(Kind::Folder),
            3 => Some(Kind::Symlink),
            4 => Some(Kind::Fifo),
            5 => Some(Kind::Socket),
            _ => None,
        }
    }
}

/// Where each region of an image lies, worked out from the counts in its header. Every image has
/// exactly this layout, so the reader checks it with arithmetic and trusts no stored offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// Rows of the entry table.
    pub count: u64,
    /// Entries of the number table: the highest entry number, plus one.
    pub numbers: u64,
    /// Bytes of the path region.
    pub paths_len: u64,
    /// Slots of the path index, a power of two.
    pub slots: u64,
    /// Bytes of the data region.
    pub data_len: u64,
    /// Rows of the shared table.
    pub shared: u64,
    /// Offset of the entry table.
    pub entries_off: u64,
    /// Offset of the number table.
    pub numbers_off: u64,
    /// Offset of the digest table, one digest for each row.
    pub digests_off: u64,
    /// Offset of the stat table, one row for each entry, read only by a refresh.
    pub stats_off: u64,
    /// Offset of the path region.
    pub paths_off: u64,
    /// Offset of the path index.
    pub index_off: u64,
    /// Offset of the shared table, right after the path index; with no shared image it takes no
    /// room, so the data region starts where it would without one.
    pub shared_off: u64,
    /// Offset of the data region, on a [`PAGE`] boundary.
    pub data_off: u64,
    /// The length of the whole image.
    pub total: u64,
}

const fn align(x: u64, to: u64) -> Option<u64> {
    match x.checked_add(to - 1) {
        Some(y) => Some(y / to * to),
        None => None,
    }
}

/// The number of slots of the path index for `count` entries: a power of two, at least twice them.
pub fn slots_for(count: u64) -> Option<u64> {
    count.checked_mul(2)?.max(2).checked_next_power_of_two()
}

impl Layout {
    /// The layout of an image with these counts, or `None` if they overflow.
    pub fn new(
        count: u64,
        numbers: u64,
        paths_len: u64,
        slots: u64,
        data_len: u64,
        shared: u64,
    ) -> Option<Layout> {
        let entries_off = HEADER_LEN;
        let numbers_off = entries_off.checked_add(count.checked_mul(ENTRY_LEN)?)?;
        let digests_off = align(numbers_off.checked_add(numbers.checked_mul(4)?)?, 8)?;
        let stats_off = digests_off.checked_add(count.checked_mul(DIGEST_LEN)?)?;
        let paths_off = stats_off.checked_add(count.checked_mul(STAT_LEN)?)?;
        let index_off = align(paths_off.checked_add(paths_len)?, 8)?;
        let shared_off = index_off.checked_add(slots.checked_mul(SLOT_LEN)?)?;
        let data_off = align(
            shared_off.checked_add(shared.checked_mul(SHARED_LEN)?)?,
            PAGE,
        )?;
        let total = data_off.checked_add(data_len)?;
        Some(Layout {
            count,
            numbers,
            paths_len,
            slots,
            data_len,
            shared,
            entries_off,
            numbers_off,
            digests_off,
            stats_off,
            paths_off,
            index_off,
            shared_off,
            data_off,
            total,
        })
    }

    /// Parses and validates a 256-byte image header, returning its region [`Layout`].
    ///
    /// Checks [`MAGIC`], [`VERSION`], zeroed flags and reserved bytes, entry/number/slot/shared
    /// invariants, base-data consistency, and layout overflow without reading the rest of the file.
    pub fn from_header(header: &[u8; HEADER_SIZE]) -> Result<Layout, Error> {
        if header[..8] != MAGIC {
            return Err(Error::NotAnImage);
        }
        let version = u32_at(header, H_VERSION);
        if version != VERSION {
            return Err(Error::UnsupportedVersion { found: version });
        }
        if u32_at(header, H_FLAGS) != 0 || header[H_RESERVED..].iter().any(|&b| b != 0) {
            return Err(Error::Damaged { part: Part::Header });
        }
        let count = u64::from(u32_at(header, H_COUNT));
        let numbers = u64::from(u32_at(header, H_NUMBERS));
        let paths_len = u64_at(header, H_PATHS_LEN);
        let slots = u64_at(header, H_SLOTS);
        let data_len = u64_at(header, H_DATA_LEN);
        let shared = u64::from(u32_at(header, H_SHARED));
        if count == 0
            || shared > MAX_SHARED as u64
            || numbers < count
            || numbers > u64::from(MAX_NUMBERS)
            || Some(slots) != slots_for(count)
        {
            return Err(Error::Damaged { part: Part::Header });
        }
        if header[H_BASE..H_BASE + 32] == [0; 32] && u64_at(header, H_BASE_DATA) != 0 {
            return Err(Error::Damaged { part: Part::Header });
        }
        Layout::new(count, numbers, paths_len, slots, data_len, shared)
            .ok_or(Error::Damaged { part: Part::Header })
    }
}

#[inline]
pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

#[inline]
pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    let mut w = [0u8; 4];
    w.copy_from_slice(&b[at..at + 4]);
    u32::from_le_bytes(w)
}

#[inline]
pub fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut w = [0u8; 8];
    w.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_header(
        count: u32,
        numbers: u32,
        paths_len: u64,
        data_len: u64,
        shared: u32,
    ) -> [u8; HEADER_SIZE] {
        let mut h = [0u8; HEADER_SIZE];
        h[..8].copy_from_slice(&MAGIC);
        h[H_VERSION..H_VERSION + 4].copy_from_slice(&VERSION.to_le_bytes());
        h[H_COUNT..H_COUNT + 4].copy_from_slice(&count.to_le_bytes());
        h[H_NUMBERS..H_NUMBERS + 4].copy_from_slice(&numbers.to_le_bytes());
        h[H_PATHS_LEN..H_PATHS_LEN + 8].copy_from_slice(&paths_len.to_le_bytes());
        let slots = slots_for(u64::from(count)).unwrap();
        h[H_SLOTS..H_SLOTS + 8].copy_from_slice(&slots.to_le_bytes());
        h[H_DATA_LEN..H_DATA_LEN + 8].copy_from_slice(&data_len.to_le_bytes());
        h[H_SHARED..H_SHARED + 4].copy_from_slice(&shared.to_le_bytes());
        h
    }

    #[test]
    fn from_header_parses_valid_header_and_rejects_invalid_fields() {
        let h = valid_header(5, 8, 123, 4096, 2);
        let expected = Layout::new(5, 8, 123, slots_for(5).unwrap(), 4096, 2).unwrap();
        assert_eq!(Layout::from_header(&h), Ok(expected));

        // Bad magic.
        let mut bad = h;
        bad[0] ^= 1;
        assert_eq!(Layout::from_header(&bad), Err(Error::NotAnImage));

        // Unsupported version.
        let mut bad = h;
        bad[H_VERSION..H_VERSION + 4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::UnsupportedVersion { found: 99 })
        );

        // Non-zero flags or reserved bytes.
        let mut bad = h;
        bad[H_FLAGS] = 1;
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );
        let mut bad = h;
        bad[HEADER_SIZE - 1] = 1;
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );

        // Too many shared images.
        let mut bad = h;
        bad[H_SHARED..H_SHARED + 4].copy_from_slice(&((MAX_SHARED as u32) + 1).to_le_bytes());
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );

        // Base data length without base digest.
        let mut bad = h;
        bad[H_BASE_DATA..H_BASE_DATA + 8].copy_from_slice(&16u64.to_le_bytes());
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );

        // Zero count or mismatched slots.
        let mut bad = h;
        bad[H_COUNT..H_COUNT + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );
        let mut bad = h;
        bad[H_SLOTS..H_SLOTS + 8].copy_from_slice(&4u64.to_le_bytes());
        assert_eq!(
            Layout::from_header(&bad),
            Err(Error::Damaged { part: Part::Header })
        );
    }
}
