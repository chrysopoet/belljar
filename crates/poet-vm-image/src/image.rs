//! Reading an image: borrowed bytes in, entry numbers and borrowed bytes out, nothing allocated
//! (ADR k7qa). Every access is checked, so no bytes make it panic.

use crate::error::{Error, Part};
use crate::format::*;
use crate::sip;

/// An entry number: the identity of an entry, kept across refreshes, and the inode number a program
/// sees (ADR k7qa).
pub type Number = u32;

/// An image, read in place from its bytes, such as a mapping of its file.
#[derive(Clone, Copy)]
pub struct Image<'a> {
    layout: Layout,
    entries: &'a [u8],
    numbers: &'a [u8],
    digests: &'a [u8],
    stats: &'a [u8],
    paths: &'a [u8],
    index: &'a [u8],
    data: &'a [u8],
    data_off: u64,
    key: [u8; 16],
    root: [u8; 32],
    base: [u8; 32],
    base_data_len: u64,
    base_data: &'a [u8],
    base_data_off: u64,
    shared_table: &'a [u8],
    shared: [Region<'a>; MAX_SHARED],
}

/// The data region of a shared image, as the image that names it reads it.
#[derive(Clone, Copy)]
struct Region<'a> {
    data: &'a [u8],
    off: u64,
}

const NO_REGION: Region<'static> = Region { data: &[], off: 0 };

/// Which file holds an entry's data: the image itself, the base image it names, or one of the
/// shared images it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// The image's own data region.
    Image,
    /// The base image's data region.
    Base,
    /// The data region of the shared image of this index, in the order the image names them.
    Shared(u16),
}

/// One entry of an image, borrowed from it.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    row: u32,
    raw: &'a [u8],
    digest: &'a [u8],
    stat: &'a [u8],
    path: &'a [u8],
    kind: Kind,
}

fn damaged(part: Part) -> Error {
    Error::Damaged { part }
}

fn region(bytes: &[u8], off: u64, len: u64, part: Part) -> Result<&[u8], Error> {
    let off = usize::try_from(off).map_err(|_| damaged(part))?;
    let len = usize::try_from(len).map_err(|_| damaged(part))?;
    let end = off.checked_add(len).ok_or(damaged(part))?;
    bytes.get(off..end).ok_or(damaged(part))
}

impl<'a> Image<'a> {
    /// Reads the header of `bytes` and checks that every region lies where the format puts it.
    /// It costs the same for every size of image: the entries themselves are checked when each is
    /// read, and all of them by [`Image::verify`]. An image made by a refresh that keeps data in a
    /// base image is opened with [`Image::open_on`].
    pub fn open(bytes: &'a [u8]) -> Result<Image<'a>, Error> {
        Image::open_with(bytes, None, &[])
    }

    /// Opens an image whose unchanged files' data is in `base`, the image it names by digest. A
    /// base has no base of its own. An image that names no base opens here too.
    pub fn open_on(bytes: &'a [u8], base: &Image<'a>) -> Result<Image<'a>, Error> {
        Image::open_with(bytes, Some(base), &[])
    }

    /// Opens an image with its base, if it names one, and its shared images, in the order it
    /// names them ([`Image::shared_digest`]). A base has no base of its own, and a shared image
    /// is whole: no base and no shared image of its own. Only their data regions are read.
    ///
    /// A base named and not given is [`Error::NeedsBase`], and one that is not the named one
    /// [`Error::WrongBase`]; a shared image missing is [`Error::NeedsShared`], and one given
    /// that is not the named one, or one more than the image names, [`Error::WrongShared`].
    pub fn open_with(
        bytes: &'a [u8],
        base: Option<&Image<'a>>,
        shared: &[Image<'a>],
    ) -> Result<Image<'a>, Error> {
        let mut image = Image::open_any(bytes)?;
        if image.base != [0; 32] {
            let base = base.ok_or(Error::NeedsBase { digest: image.base })?;
            if base.base != [0; 32]
                || base.root != image.base
                || base.data.len() as u64 != image.base_data_len
            {
                return Err(Error::WrongBase { digest: image.base });
            }
            image.base_data = base.data;
            image.base_data_off = base.data_off;
        }
        let count = image.shared_count();
        for (k, given) in shared.iter().enumerate() {
            let Some(digest) = image.shared_digest(k as u16) else {
                return Err(Error::WrongShared { digest: given.root });
            };
            if given.base != [0; 32]
                || given.shared_count() != 0
                || given.root != digest
                || given.data.len() as u64 != image.shared_data_len(k as u16).unwrap_or(0)
            {
                return Err(Error::WrongShared { digest });
            }
            image.shared[k] = Region {
                data: given.data,
                off: given.data_off,
            };
        }
        if let Some(digest) = image.shared_digest(shared.len().min(usize::from(count)) as u16) {
            return Err(Error::NeedsShared { digest });
        }
        Ok(image)
    }

    /// Opens an image's tables with neither its base nor its shared images: listings, digests
    /// and its own data read, and a file whose bytes are in a base or a shared image is
    /// [`Error::NeedsBase`] or [`Error::NeedsShared`] when read. For an image given as the base or
    /// a shared image of another, whose data region alone is read.
    pub fn open_tables(bytes: &'a [u8]) -> Result<Image<'a>, Error> {
        Image::open_any(bytes)
    }

    /// The number of shared images the image names; 0 for most images.
    pub fn shared_count(&self) -> u16 {
        (self.shared_table.len() as u64 / SHARED_LEN) as u16
    }

    /// The root digest of the shared image of index `k`, if the image names one there.
    pub fn shared_digest(&self, k: u16) -> Option<[u8; 32]> {
        let at = usize::from(k) * SHARED_LEN as usize;
        let row = self.shared_table.get(at..at + SHARED_LEN as usize)?;
        let mut d = [0u8; 32];
        d.copy_from_slice(&row[..32]);
        Some(d)
    }

    /// The length of the data region of the shared image of index `k`, as the image records it.
    pub fn shared_data_len(&self, k: u16) -> Option<u64> {
        let at = usize::from(k) * SHARED_LEN as usize;
        let row = self.shared_table.get(at..at + SHARED_LEN as usize)?;
        Some(u64_at(row, 32))
    }

    /// The length of the base's data region the image records; 0 with no base.
    pub fn base_data_len(&self) -> u64 {
        self.base_data_len
    }

    /// The root digest of the base image this image needs, if it needs one.
    pub fn base(&self) -> Option<[u8; 32]> {
        (self.base != [0; 32]).then_some(self.base)
    }

    fn open_any(bytes: &'a [u8]) -> Result<Image<'a>, Error> {
        let header = bytes.get(..HEADER_LEN as usize).ok_or(Error::NotAnImage)?;
        if header[..8] != MAGIC {
            return Err(Error::NotAnImage);
        }
        let version = u32_at(header, H_VERSION);
        if version != VERSION {
            return Err(Error::UnsupportedVersion { found: version });
        }
        if u32_at(header, H_FLAGS) != 0 || header[H_RESERVED..].iter().any(|&b| b != 0) {
            return Err(damaged(Part::Header));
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
            return Err(damaged(Part::Header));
        }
        let layout = Layout::new(count, numbers, paths_len, slots, data_len, shared)
            .ok_or(damaged(Part::Header))?;
        if layout.total != bytes.len() as u64 {
            return Err(damaged(Part::Header));
        }
        let mut key = [0u8; 16];
        key.copy_from_slice(&header[H_KEY..H_KEY + 16]);
        let mut root = [0u8; 32];
        root.copy_from_slice(&header[H_ROOT..H_ROOT + 32]);
        let mut base = [0u8; 32];
        base.copy_from_slice(&header[H_BASE..H_BASE + 32]);
        let base_data_len = u64_at(header, H_BASE_DATA);
        if base == [0; 32] && base_data_len != 0 {
            return Err(damaged(Part::Header));
        }
        Ok(Image {
            layout,
            entries: region(bytes, layout.entries_off, count * ENTRY_LEN, Part::Entries)?,
            numbers: region(bytes, layout.numbers_off, numbers * 4, Part::Numbers)?,
            digests: region(bytes, layout.digests_off, count * DIGEST_LEN, Part::Digests)?,
            stats: region(bytes, layout.stats_off, count * STAT_LEN, Part::Stats)?,
            paths: region(bytes, layout.paths_off, paths_len, Part::Paths)?,
            index: region(bytes, layout.index_off, slots * SLOT_LEN, Part::Index)?,
            data: region(bytes, layout.data_off, data_len, Part::Data)?,
            data_off: layout.data_off,
            key,
            root,
            base,
            base_data_len,
            base_data: &[],
            base_data_off: 0,
            shared_table: region(bytes, layout.shared_off, shared * SHARED_LEN, Part::Shared)?,
            shared: [NO_REGION; MAX_SHARED],
        })
    }

    /// The root digest: the Merkle root over every path, kind, mode and content.
    pub fn digest(&self) -> [u8; 32] {
        self.root
    }

    /// The number of entries.
    pub fn len(&self) -> u32 {
        self.layout.count as u32
    }

    /// Whether the image holds only its root folder.
    pub fn is_empty(&self) -> bool {
        self.layout.count == 1
    }

    /// The highest entry number plus one: the size of a read set for this image.
    pub fn number_space(&self) -> u32 {
        self.layout.numbers as u32
    }

    /// The layout of the image's regions.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The root folder, whose path is empty.
    pub fn root(&self) -> Result<Entry<'a>, Error> {
        let root = self.at_row(0)?;
        if root.kind != Kind::Folder || !root.path.is_empty() {
            return Err(damaged(Part::Entries));
        }
        Ok(root)
    }

    /// The entry in `row` of the sorted table.
    pub(crate) fn at_row(&self, row: u32) -> Result<Entry<'a>, Error> {
        let start = (row as usize)
            .checked_mul(ENTRY_LEN as usize)
            .ok_or(damaged(Part::Entries))?;
        let raw = self
            .entries
            .get(start..start + ENTRY_LEN as usize)
            .ok_or(damaged(Part::Entries))?;
        let kind = Kind::from_byte(raw[E_KIND]).ok_or(damaged(Part::Entries))?;
        let path_off = u32_at(raw, E_PATH_OFF) as usize;
        let path_len = u32_at(raw, E_PATH_LEN) as usize;
        let path = path_off
            .checked_add(path_len)
            .and_then(|end| self.paths.get(path_off..end))
            .ok_or(damaged(Part::Paths))?;
        let flags = raw[E_FLAGS];
        let shared_index = u16_at(raw, E_SHARED);
        if flags & !(FLAG_IN_BASE | FLAG_IN_SHARED) != 0
            || flags == FLAG_IN_BASE | FLAG_IN_SHARED
            || (flags & FLAG_IN_SHARED == 0 && shared_index != 0)
            || (flags != 0 && (kind == Kind::Folder || kind.is_node()))
            || (kind.is_node() && u64_at(raw, E_SIZE) != 0)
        {
            return Err(damaged(Part::Entries));
        }
        if kind != Kind::Folder {
            let off = u64_at(raw, E_DATA);
            let size = u64_at(raw, E_SIZE);
            // Data in the base is checked against the base's length the header records, so an
            // image is checked the same whether or not its base is open.
            let limit = if flags & FLAG_IN_BASE != 0 {
                if self.base == [0; 32] {
                    return Err(damaged(Part::Entries));
                }
                self.base_data_len
            } else if flags & FLAG_IN_SHARED != 0 {
                self.shared_data_len(shared_index)
                    .ok_or(damaged(Part::Entries))?
            } else {
                self.data.len() as u64
            };
            if off.checked_add(size).is_none_or(|end| end > limit) {
                return Err(damaged(Part::Data));
            }
        }
        let at = row as usize * DIGEST_LEN as usize;
        let digest = self
            .digests
            .get(at..at + DIGEST_LEN as usize)
            .ok_or(damaged(Part::Digests))?;
        let at = row as usize * STAT_LEN as usize;
        let stat = self
            .stats
            .get(at..at + STAT_LEN as usize)
            .ok_or(damaged(Part::Stats))?;
        Ok(Entry {
            row,
            raw,
            digest,
            stat,
            path,
            kind,
        })
    }

    /// The entry with entry number `number`.
    pub fn entry(&self, number: Number) -> Result<Entry<'a>, Error> {
        let at = (number as usize)
            .checked_mul(4)
            .ok_or(Error::NoSuchEntry { number })?;
        let row = self
            .numbers
            .get(at..at + 4)
            .map(|b| u32_at(b, 0))
            .ok_or(Error::NoSuchEntry { number })?;
        if row == NO_ROW {
            return Err(Error::NoSuchEntry { number });
        }
        let entry = self.at_row(row)?;
        if entry.number() != number {
            return Err(damaged(Part::Numbers));
        }
        Ok(entry)
    }

    /// Finds the entry whose normalised path is the concatenation of `parts` (no leading `/`, no
    /// `.`, `..` or repeated `/`; the root is the empty path), in the stored path index.
    fn find_parts(&self, parts: &[&[u8]]) -> Result<Option<Entry<'a>>, Error> {
        let hash = sip::hash(&self.key, parts);
        let tag = hash >> 32;
        let mask = self.layout.slots - 1;
        let mut at = hash & mask;
        // A damaged index might hold no empty slot; it is read at most once round.
        for _ in 0..self.layout.slots {
            let slot = u64_at(self.index, (at * SLOT_LEN) as usize);
            if slot == EMPTY_SLOT {
                return Ok(None);
            }
            if slot >> 32 == tag {
                let entry = self.entry(slot as u32).map_err(|e| match e {
                    Error::NoSuchEntry { .. } => damaged(Part::Index),
                    other => other,
                })?;
                if equals_parts(entry.path, parts) {
                    return Ok(Some(entry));
                }
            }
            at = (at + 1) & mask;
        }
        Ok(None)
    }

    /// Finds the entry with the normalised path `path`: no leading `/`, no `.`, `..` or repeated
    /// `/`, and the empty path for the root. Other paths are resolved with [`crate::resolve`].
    pub fn find(&self, path: &[u8]) -> Result<Option<Entry<'a>>, Error> {
        self.find_parts(&[path])
    }

    /// Finds `name` in `folder`.
    pub fn find_child(&self, folder: &Entry<'a>, name: &[u8]) -> Result<Option<Entry<'a>>, Error> {
        if folder.kind != Kind::Folder {
            return Err(Error::NotAFolder {
                number: folder.number(),
            });
        }
        if folder.path.is_empty() {
            self.find_parts(&[name])
        } else {
            self.find_parts(&[folder.path, b"/", name])
        }
    }

    /// The entries of `folder`, in the order of their names' bytes.
    pub fn list(&self, folder: &Entry<'a>) -> Result<Children<'a>, Error> {
        let (first, end) = self.range(folder)?;
        Ok(Children {
            image: *self,
            next: first,
            end,
        })
    }

    /// The rows of `folder`'s entries: the first, and one past the last. They come after the
    /// folder's own row.
    pub(crate) fn range(&self, folder: &Entry<'a>) -> Result<(u32, u32), Error> {
        if folder.kind != Kind::Folder {
            return Err(Error::NotAFolder {
                number: folder.number(),
            });
        }
        let first = u32_at(folder.raw, E_FIRST);
        let count = u32_at(folder.raw, E_COUNT);
        let end = first.checked_add(count).ok_or(damaged(Part::Entries))?;
        if u64::from(end) > self.layout.count || (count > 0 && first <= folder.row) {
            return Err(damaged(Part::Entries));
        }
        Ok((first, end))
    }

    /// The folder that holds `entry`; the root's parent is the root.
    pub fn parent(&self, entry: &Entry<'a>) -> Result<Entry<'a>, Error> {
        let row = u32_at(entry.raw, E_PARENT);
        if entry.row != 0 && row >= entry.row {
            return Err(damaged(Part::Entries));
        }
        let parent = self.at_row(row)?;
        if parent.kind != Kind::Folder {
            return Err(damaged(Part::Entries));
        }
        Ok(parent)
    }

    /// Copies the bytes of file `entry` from `offset` into `buf`, and returns how many: fewer than
    /// `buf` holds only at the end of the file, and none past it.
    pub fn read_at(&self, entry: &Entry<'a>, offset: u64, buf: &mut [u8]) -> Result<usize, Error> {
        let bytes = self.content(entry)?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        let n = buf.len().min(bytes.len() - start);
        buf[..n].copy_from_slice(&bytes[start..start + n]);
        Ok(n)
    }

    /// The whole content of file `entry`, borrowed from the image.
    pub fn content(&self, entry: &Entry<'a>) -> Result<&'a [u8], Error> {
        if entry.kind != Kind::File {
            return Err(Error::NotAFile {
                number: entry.number(),
            });
        }
        self.data_of(entry)
    }

    /// The target of symlink `entry`, as stored: bytes, relative or absolute.
    pub fn link_target(&self, entry: &Entry<'a>) -> Result<&'a [u8], Error> {
        if entry.kind != Kind::Symlink {
            return Err(Error::NotASymlink {
                number: entry.number(),
            });
        }
        self.data_of(entry)
    }

    /// Where the data of `entry` lies: which file holds it, its offset from that file's start,
    /// and its length. A folder has none.
    pub fn data_range(&self, entry: &Entry<'a>) -> Option<(Holder, u64, u64)> {
        if entry.kind == Kind::Folder || entry.kind.is_node() {
            return None;
        }
        let off = u64_at(entry.raw, E_DATA);
        Some(match entry.holder() {
            Holder::Image => (Holder::Image, self.data_off + off, entry.size()),
            Holder::Base => (Holder::Base, self.base_data_off + off, entry.size()),
            Holder::Shared(k) => (
                Holder::Shared(k),
                self.shared[usize::from(k)].off + off,
                entry.size(),
            ),
        })
    }

    fn data_of(&self, entry: &Entry<'a>) -> Result<&'a [u8], Error> {
        // at_row checked the range against the region's length.
        let off = u64_at(entry.raw, E_DATA) as usize;
        let size = entry.size() as usize;
        let (region, missing) = match entry.holder() {
            Holder::Image => (self.data, Error::Damaged { part: Part::Data }),
            Holder::Base => (self.base_data, Error::NeedsBase { digest: self.base }),
            Holder::Shared(k) => (
                // at_row checked the index against the table.
                self.shared[usize::from(k)].data,
                Error::NeedsShared {
                    digest: self.shared_digest(k).unwrap_or([0; 32]),
                },
            ),
        };
        region.get(off..off + size).ok_or(missing)
    }

    /// Checks every entry, table and reference of the image, once, in time proportional to its
    /// size: the check a host makes before another process maps the image. After it, no read of a
    /// listed entry fails as damaged.
    pub fn verify(&self) -> Result<(), Error> {
        let root = self.root()?;
        if root.number() >= self.number_space() {
            return Err(damaged(Part::Numbers));
        }
        let mut seen = 0u64;
        for row in 0..self.layout.count as u32 {
            let entry = self.at_row(row)?;
            if self.entry(entry.number())?.row != row {
                return Err(damaged(Part::Numbers));
            }
            let parent = self.parent(&entry)?;
            if row != 0 {
                let first = u32_at(parent.raw, E_FIRST);
                let count = u32_at(parent.raw, E_COUNT);
                if row < first || row - first >= count {
                    return Err(damaged(Part::Entries));
                }
                if !path_extends(entry.path, parent.path) {
                    return Err(damaged(Part::Paths));
                }
            }
            if entry.kind == Kind::Folder {
                let children = self.list(&entry)?;
                let mut last: Option<&[u8]> = None;
                for child in children {
                    let child = child?;
                    if child.parent_row() != row {
                        return Err(damaged(Part::Entries));
                    }
                    if last.is_some_and(|l| l >= child.name()) {
                        return Err(damaged(Part::Entries));
                    }
                    last = Some(child.name());
                }
            }
            match self.find(entry.path)? {
                Some(found) if found.row == row => {}
                _ => return Err(damaged(Part::Index)),
            }
        }
        for at in 0..self.layout.numbers {
            if u32_at(self.numbers, (at * 4) as usize) != NO_ROW {
                seen += 1;
            }
        }
        if seen != self.layout.count {
            return Err(damaged(Part::Numbers));
        }
        let mut used = 0u64;
        for at in 0..self.layout.slots {
            if u64_at(self.index, (at * SLOT_LEN) as usize) != EMPTY_SLOT {
                used += 1;
            }
        }
        if used != self.layout.count {
            return Err(damaged(Part::Index));
        }
        Ok(())
    }
}

/// Whether `path` is `parent` joined with one name.
fn path_extends(path: &[u8], parent: &[u8]) -> bool {
    let name = if parent.is_empty() {
        path
    } else {
        match path.strip_prefix(parent).and_then(|r| r.strip_prefix(b"/")) {
            Some(name) => name,
            None => return false,
        }
    };
    valid_name(name)
}

/// Whether `name` can be one component of a path: not empty, not `.` or `..`, no `/` or NUL.
pub fn valid_name(name: &[u8]) -> bool {
    !name.is_empty() && name != b"." && name != b".." && !name.iter().any(|&b| b == b'/' || b == 0)
}

fn equals_parts(path: &[u8], parts: &[&[u8]]) -> bool {
    let mut rest = path;
    for part in parts {
        match rest.strip_prefix(*part) {
            Some(r) => rest = r,
            None => return false,
        }
    }
    rest.is_empty()
}

impl<'a> Entry<'a> {
    /// The entry number.
    pub fn number(&self) -> Number {
        u32_at(self.raw, E_NUMBER)
    }

    /// What the entry is.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The POSIX mode bits, permissions included, without the file type.
    pub fn mode(&self) -> u32 {
        u32_at(self.raw, E_MODE)
    }

    /// A file's length, a symlink target's length, or 0 for a folder.
    pub fn size(&self) -> u64 {
        if self.kind == Kind::Folder {
            0
        } else {
            u64_at(self.raw, E_SIZE)
        }
    }

    /// The modification time, in seconds and nanoseconds since the Unix epoch.
    pub fn modified(&self) -> (i64, u32) {
        (
            u64_at(self.raw, E_MTIME_S) as i64,
            u32_at(self.raw, E_MTIME_NS),
        )
    }

    /// The SHA-256 of a file's content; for a folder or a symlink, its node in the Merkle tree.
    pub fn digest(&self) -> [u8; 32] {
        let mut d = [0u8; 32];
        d.copy_from_slice(self.digest);
        d
    }

    /// The normalised path from the image's root; empty for the root.
    pub fn path(&self) -> &'a [u8] {
        self.path
    }

    /// The last component of the path; empty for the root.
    pub fn name(&self) -> &'a [u8] {
        match self.path.iter().rposition(|&b| b == b'/') {
            Some(i) => &self.path[i + 1..],
            None => self.path,
        }
    }

    /// The number of entries in a folder; 0 for anything else.
    pub fn child_count(&self) -> u32 {
        if self.kind == Kind::Folder {
            u32_at(self.raw, E_COUNT)
        } else {
            0
        }
    }

    #[cfg(feature = "std")]
    pub(crate) fn raw(&self) -> &'a [u8] {
        self.raw
    }

    /// Which file holds the entry's data.
    pub fn holder(&self) -> Holder {
        let flags = self.raw[E_FLAGS];
        if flags & FLAG_IN_BASE != 0 {
            Holder::Base
        } else if flags & FLAG_IN_SHARED != 0 {
            Holder::Shared(u16_at(self.raw, E_SHARED))
        } else {
            Holder::Image
        }
    }

    /// The host's inode number of the entry when it was packed: what a refresh by walk compares,
    /// not the entry's identity in the image, which is [`Entry::number`].
    pub fn host_inode(&self) -> u64 {
        u64_at(self.stat, 0)
    }

    /// The host's change time of the entry when it was packed, in seconds and nanoseconds.
    pub fn changed(&self) -> (i64, u32) {
        (u64_at(self.stat, 8) as i64, u32_at(self.stat, 16))
    }

    /// The entry's row in the sorted table.
    pub(crate) fn row(&self) -> u32 {
        self.row
    }

    fn parent_row(&self) -> u32 {
        u32_at(self.raw, E_PARENT)
    }
}

/// The entries of a folder, from [`Image::list`].
pub struct Children<'a> {
    image: Image<'a>,
    next: u32,
    end: u32,
}

impl<'a> Iterator for Children<'a> {
    type Item = Result<Entry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let row = self.next;
        self.next += 1;
        Some(self.image.at_row(row))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = (self.end - self.next) as usize;
        (n, Some(n))
    }

    /// Skips `n` entries without reading them: a reader that lists a folder in several calls
    /// resumes where it stopped in constant time (ADR w5ne).
    fn nth(&mut self, n: usize) -> Option<Self::Item> {
        let left = (self.end - self.next) as usize;
        if n >= left {
            self.next = self.end;
            return None;
        }
        self.next += n as u32;
        self.next()
    }
}
