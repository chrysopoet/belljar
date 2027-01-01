//! Read-only layer inspection, verification, and changeset iteration ([`LayerView`]).

use crate::format::{Kind, PAGE, u32_at, u64_at};
use crate::image::{Image, Number};
use crate::sip;

use super::{
    Capacity, Change, EXTENT_LEN, F_BASE, F_SMALL, F_WHITEOUT, L_DATA_PAGES, L_DATA_USED,
    L_ENTRIES, L_EXTENTS, L_EXTENTS_USED, L_FROZEN, L_GENERATION, L_HEADER_END, L_PATHS,
    L_PATHS_USED, L_ROOT, L_ROWS, L_SPILLED, L_TABLES_AT, L_VERSION, LAYER_MAGIC, LAYER_VERSION,
    LayerError, LayerLayout, NONE, PAGE_US, R_BASE_LEN, R_BASE_NUMBER, R_FIRST_EXTENT, R_FLAGS,
    R_KIND, R_MODE, R_NEXT, R_NUMBER, R_PATH_LEN, R_PATH_OFF, R_SIZE, R_SMALL_CAP, R_SMALL_OFF,
    R_SMALL_PAGE, R_TIME, ROW_LEN, Row, Stat, Visible, X_COUNT, X_FILE_PAGE, X_NEXT, X_PAGE, get32,
    image_stat, name_of, parent_of, u16_at, valid_path,
};

/// A layer's bytes, read: the code [`Layer`](super::Layer) and [`LayerView`] share. Every read is
/// checked against the header, so damaged bytes give [`LayerError::Damaged`], never a panic.
#[derive(Clone, Copy)]
pub(super) struct Bytes<'b, 'i, 'a> {
    pub(super) b: &'b [u8],
    pub(super) image: &'i Image<'a>,
    pub(super) lay: LayerLayout,
    pub(super) tables: u64,
    pub(super) key: [u8; 16],
}

impl<'b, 'i, 'a> Bytes<'b, 'i, 'a> {
    pub(super) fn open(b: &'b [u8], image: &'i Image<'a>) -> Result<Bytes<'b, 'i, 'a>, LayerError> {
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

    pub(super) fn h32(&self, at: usize) -> u32 {
        u32_at(self.b, at)
    }

    pub(super) fn rows(&self) -> u32 {
        self.h32(L_ROWS)
    }

    pub(super) fn data_used(&self) -> u32 {
        self.h32(L_DATA_USED)
    }

    pub(super) fn row(&self, at: u32) -> Result<Row<'b>, LayerError> {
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
    pub(super) fn find_row(&self, path: &[u8]) -> Result<Option<Row<'b>>, LayerError> {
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
    pub(super) fn folder_slot(&self, folder: &[u8]) -> Result<(u64, Option<Row<'b>>), LayerError> {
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

    pub(super) fn visible(&self, path: &[u8]) -> Result<Option<Visible<'b, 'a>>, LayerError> {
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

    pub(super) fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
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
    pub(super) fn page_of(&self, row: &Row<'_>, k: u32) -> Result<Option<u32>, LayerError> {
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

    pub(super) fn read_at(
        &self,
        path: &[u8],
        offset: u64,
        buf: &mut [u8],
    ) -> Result<usize, LayerError> {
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
    pub(super) fn list(
        &self,
        path: &[u8],
        f: &mut dyn FnMut(&[u8], Stat),
    ) -> Result<(), LayerError> {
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
    pub(super) bytes: Bytes<'b, 'i, 'a>,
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
