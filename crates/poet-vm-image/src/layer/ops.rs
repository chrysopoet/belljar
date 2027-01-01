//! Filesystem mutation operations (`create`, `write`, `truncate`, `remove`, `rename`) on [`Layer`].

use crate::format::{Kind, PAGE, u32_at};

use super::write::Layer;
use super::{
    EXTENT_LEN, F_BASE, F_SMALL, F_WHITEOUT, L_EXTENTS_USED, L_PATHS_USED, L_ROWS, L_SHARED_PAGE,
    L_SHARED_USED, LayerError, NONE, PAGE_US, PATH_MAX, R_BASE_LEN, R_BASE_NUMBER, R_FIRST_EXTENT,
    R_KIND, R_MODE, R_NEXT, R_NUMBER, R_PATH_LEN, R_PATH_OFF, R_SIZE, R_SMALL_CAP, R_SMALL_OFF,
    R_SMALL_PAGE, ROW_LEN, SMALL_MIN, Visible, X_COUNT, X_FILE_PAGE, X_NEXT, X_PAGE, parent_of,
    put32, time_of, valid_path,
};

impl<'m, 'i, 'a> Layer<'m, 'i, 'a> {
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
}
