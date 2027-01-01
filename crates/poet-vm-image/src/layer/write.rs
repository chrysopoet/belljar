//! Mutable [`Layer`] lifecycle, checkpointing, spilling, and low-level row/page bookkeeping.

use crate::format::{Kind, PAGE, u32_at, u64_at};
use crate::image::{Image, Number};
use crate::sip;

use super::view::Bytes;
use super::{
    CP_HEADER, CP_MAGIC, CP_SUM, Capacity, EXTENT_LEN, F_WHITEOUT, FileHeader, L_DATA_PAGES,
    L_DATA_USED, L_ENTRIES, L_EXTENTS, L_EXTENTS_USED, L_FROZEN, L_GENERATION, L_NEXT_NUMBER,
    L_PATHS, L_PATHS_USED, L_ROOT, L_ROWS, L_SHARED_PAGE, L_SHARED_USED, L_SPILLED, L_TABLES_AT,
    L_VERSION, LAYER_MAGIC, LAYER_VERSION, LayerError, LayerLayout, LayerView, NONE, PAGE_US,
    R_BASE_LEN, R_BASE_NUMBER, R_FIRST_EXTENT, R_FLAGS, R_KIND, R_MODE, R_NEXT, R_NUMBER,
    R_PATH_LEN, R_PATH_OFF, R_SIZE, R_SMALL_CAP, R_SMALL_OFF, R_SMALL_PAGE, R_TIME, ROW_LEN, Row,
    Stat, parent_of, put16, put32, put64, used_regions,
};

/// A layer being written over an image, in memory the caller gives.
pub struct Layer<'m, 'i, 'a> {
    pub(super) mem: &'m mut [u8],
    pub(super) image: &'i Image<'a>,
    pub(super) lay: LayerLayout,
    pub(super) budget: u32,
    pub(super) key: [u8; 16],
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
    /// not grow with the layer. For memory only `poet-vm-image` writes; every read is still
    /// checked.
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

    pub(super) fn bytes(&self) -> Bytes<'_, 'i, 'a> {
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

    pub(super) fn h(&self, at: usize) -> u32 {
        u32_at(self.mem, at)
    }

    pub(super) fn set(&mut self, at: usize, v: u32) {
        put32(self.mem, at as u64, v);
    }

    /// The data pages written so far, and the first that is not spilled.
    pub fn data_pages(&self) -> (u32, u32) {
        (self.h(L_DATA_USED), self.h(L_SPILLED))
    }

    /// The data pages below this one are never written again in place: they are spilled, or a
    /// checkpoint points to them.
    pub(super) fn fixed_below(&self) -> u32 {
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
    pub(super) fn room(&self, pages: u32, extents: u32) -> Result<(), LayerError> {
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

    pub(super) fn new_page(&mut self) -> u32 {
        let p = self.h(L_DATA_USED);
        self.set(L_DATA_USED, p + 1);
        let at = (self.lay.data_off + u64::from(p) * PAGE) as usize;
        self.mem[at..at + PAGE_US].fill(0);
        p
    }

    pub(super) fn page_mut(&mut self, p: u32) -> &mut [u8] {
        let at = (self.lay.data_off + u64::from(p) * PAGE) as usize;
        &mut self.mem[at..at + PAGE_US]
    }

    pub(super) fn row_at(&self, at: u32) -> u64 {
        PAGE + self.lay.rows_off + u64::from(at) * ROW_LEN
    }

    pub(super) fn row_set32(&mut self, row: u32, field: usize, v: u32) {
        let at = self.row_at(row) + field as u64;
        put32(self.mem, at, v);
    }

    pub(super) fn row_set64(&mut self, row: u32, field: usize, v: u64) {
        let at = self.row_at(row) + field as u64;
        put64(self.mem, at, v);
    }

    pub(super) fn row_set16(&mut self, row: u32, field: usize, v: u32) {
        let at = self.row_at(row) + field as u64;
        put16(self.mem, at, v);
    }

    pub(super) fn set_time_of(&mut self, row: u32, time: i64) {
        self.row_set64(row, R_TIME, time as u64);
    }

    pub(super) fn row_flags(&mut self, row: u32, flags: u8) {
        let at = (self.row_at(row) as usize) + R_FLAGS;
        self.mem[at] = flags;
    }

    pub(super) fn check_new_row(&self, path: &[u8]) -> Result<(), LayerError> {
        let c = self.lay.capacity;
        if self.h(L_ROWS) >= c.entries
            || u64::from(self.h(L_PATHS_USED)) + path.len() as u64 > u64::from(c.path_bytes)
        {
            return Err(LayerError::Full);
        }
        Ok(())
    }

    /// The row of `path`, made if there is none: blank, as a whiteout.
    pub(super) fn row_for(&mut self, path: &[u8], number: Number) -> Result<u32, LayerError> {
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

    pub(super) fn fresh_number(&mut self) -> Result<Number, LayerError> {
        let n = self.h(L_NEXT_NUMBER);
        if n == NONE - 1 {
            return Err(LayerError::Full);
        }
        self.set(L_NEXT_NUMBER, n + 1);
        Ok(n)
    }

    /// Sets a row to a live entry of `kind`, with no data, at `time`. Its path and its place in
    /// its folder's rows stay.
    pub(super) fn make_live(&mut self, row: u32, kind: Kind, mode: u32, number: Number, time: i64) {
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

    /// A row's fields, without its path, so the layer can be changed while they are held.
    pub(super) fn live_row(&self, row: u32) -> Result<Row<'static>, LayerError> {
        let r = self.bytes().row(row)?;
        Ok(Row { path: &[], ..r })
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
