//! A layer on the machine (ADR k7qa): the layer in this process's memory, and its file, which
//! mirrors that memory page for page. A spill writes data pages at their offsets, past every page
//! a flush recorded, so it needs no sync. A flush writes the pages not yet spilled (which count as
//! spilled from then on, so no later write changes them in place), then the used parts of the
//! tables into one of two slots, an ordered sync, then the header naming that slot and another
//! ordered sync, so a crash at any point leaves the file as of the last whole flush. Pages not yet
//! flushed are lost. The folder the image was made from is never touched.

use std::fs::{self, File};
use std::path::{Path, PathBuf};

use poet_vm_image::layer::{Capacity, FileHeader, Layer, LayerError, LayerLayout};
use poet_vm_image::{Image, PAGE};

use crate::{FsError, io_error, os};

mod kept;
pub use kept::{Recording, resume_kept};

/// Why a layer operation on the machine failed.
#[derive(Debug)]
pub enum LayerFileError {
    /// The layer refused the operation; nothing changed.
    Layer(LayerError),
    /// The layer's file could not be written.
    Fs(FsError),
}

impl std::fmt::Display for LayerFileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LayerFileError::Layer(e) => e.fmt(f),
            LayerFileError::Fs(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LayerFileError {}

/// A layer being written over an image, kept in memory and spilled and flushed to its file.
///
/// The memory is a `Vec` by default ([`LayerFile::create`]). A caller that keeps the layer in
/// memory of its own, such as a guest's memory that another program writes the layer in, gives it
/// with [`LayerFile::create_in`] (ADR k7qa).
pub struct LayerFile<'i, 'a, M = Vec<u8>> {
    image: &'i Image<'a>,
    file: File,
    path: PathBuf,
    mem: M,
    lay: LayerLayout,
    budget: u32,
    generation: u64,
}

impl<'i, 'a> LayerFile<'i, 'a> {
    /// Starts an empty layer over `image`, with its file at `path`. At most `budget` data pages
    /// stay in memory unspilled.
    pub fn create(
        path: &Path,
        image: &'i Image<'a>,
        capacity: Capacity,
        budget: u32,
    ) -> Result<LayerFile<'i, 'a>, LayerFileError> {
        let lay = LayerLayout::new(capacity).ok_or(LayerFileError::Layer(LayerError::TooSmall))?;
        // Zeroed memory is mapped lazily, so untouched capacity costs nothing.
        LayerFile::create_in(path, image, capacity, budget, vec![0u8; lay.total as usize])
    }
}

/// Who puts a reopened layer's data pages in its memory ([`LayerFile::open_in`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pages {
    /// carboy reads them from the file into the memory.
    Read,
    /// The caller does: every one is spilled, so it may map the file's pages over the memory at
    /// the same offsets, [`LayerFile::spilled_bytes`], before anything reads a file through the
    /// layer.
    Left,
}

impl<'i, 'a> LayerFile<'i, 'a> {
    /// Opens the file of a layer over `image` that a flush wrote, to go on writing it, in a
    /// `Vec`: the layer is as of the file's last whole flush, and the next flush writes the
    /// other slot, as it would have in the process that wrote it.
    pub fn open(
        path: &Path,
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<LayerFile<'i, 'a>, LayerFileError> {
        let (file, header) = open_file(path, image)?;
        let mem = vec![0u8; header.layout.total as usize];
        LayerFile::open_file_in(path, file, header, image, budget, mem, Pages::Read)
    }
}

/// Opens a layer's file to read and write, and reads its header page.
fn open_file(path: &Path, image: &Image<'_>) -> Result<(File, FileHeader), LayerFileError> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .map_err(|e| LayerFileError::Fs(io_error(path, e)))?;
    let mut page = vec![0u8; PAGE as usize];
    os::read_exact_at(&file, &mut page, 0).map_err(|e| LayerFileError::Fs(io_error(path, e)))?;
    let header = FileHeader::read(&page, image).map_err(LayerFileError::Layer)?;
    Ok((file, header))
}

impl<'i, 'a, M: AsRef<[u8]> + AsMut<[u8]>> LayerFile<'i, 'a, M> {
    /// Opens the file of a layer over `image` that a flush wrote, in `mem`, the caller's memory,
    /// as [`LayerFile::open`] does: the header and the tables of the last whole flush are read
    /// into `mem` and checked, and the data pages are read too, or left to the caller
    /// ([`Pages`]). `mem` holds at least the layout's total bytes, zeroed past what is read.
    pub fn open_in(
        path: &Path,
        image: &'i Image<'a>,
        budget: u32,
        mem: M,
        pages: Pages,
    ) -> Result<LayerFile<'i, 'a, M>, LayerFileError> {
        let (file, header) = open_file(path, image)?;
        LayerFile::open_file_in(path, file, header, image, budget, mem, pages)
    }

    fn open_file_in(
        path: &Path,
        file: File,
        header: FileHeader,
        image: &'i Image<'a>,
        budget: u32,
        mut mem: M,
        pages: Pages,
    ) -> Result<LayerFile<'i, 'a, M>, LayerFileError> {
        let lay = header.layout;
        let fs_err = |e| LayerFileError::Fs(io_error(path, e));
        {
            let m = mem
                .as_mut()
                .get_mut(..lay.total as usize)
                .ok_or(LayerFileError::Layer(LayerError::TooSmall))?;
            let (head, rest) = m.split_at_mut(PAGE as usize);
            os::read_exact_at(&file, head, 0).map_err(fs_err)?;
            let (tables, data) = rest.split_at_mut(lay.tables_len as usize);
            os::read_exact_at(&file, tables, header.tables_at).map_err(fs_err)?;
            if pages == Pages::Read {
                let used = header.data_pages as usize * PAGE as usize;
                os::read_exact_at(&file, &mut data[..used], lay.data_off).map_err(fs_err)?;
            }
            Layer::resume_file(m, image, budget).map_err(LayerFileError::Layer)?;
        }
        Ok(LayerFile {
            image,
            file,
            path: path.to_path_buf(),
            mem,
            lay,
            budget,
            generation: header.generation,
        })
    }

    /// The bytes of the data pages the file holds, from the layer's start: the same range in
    /// memory and in the file. A caller that opened with [`Pages::Left`] maps them.
    pub fn spilled_bytes(&mut self) -> Result<std::ops::Range<u64>, LayerFileError> {
        let layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
            .map_err(LayerFileError::Layer)?;
        let (_, spilled) = layer.data_pages();
        Ok(self.lay.data_off..self.lay.data_off + u64::from(spilled) * PAGE)
    }

    /// Starts an empty layer over `image` in `mem`, the caller's memory, with its file at `path`.
    /// `mem` holds at least the layout's total bytes; the layer is written at its start. Between
    /// calls on this value, another writer may change the layer in `mem` through carboy's
    /// [`Layer`], as a guest does: each call takes it up again from its header.
    pub fn create_in(
        path: &Path,
        image: &'i Image<'a>,
        capacity: Capacity,
        budget: u32,
        mut mem: M,
    ) -> Result<LayerFile<'i, 'a, M>, LayerFileError> {
        let lay = LayerLayout::new(capacity).ok_or(LayerFileError::Layer(LayerError::TooSmall))?;
        let len = lay.total + lay.tables_len;
        Layer::new(mem.as_mut(), image, capacity, budget).map_err(LayerFileError::Layer)?;
        let file = File::create(path).map_err(|e| LayerFileError::Fs(io_error(path, e)))?;
        file.set_len(len)
            .map_err(|e| LayerFileError::Fs(io_error(path, e)))?;
        Ok(LayerFile {
            image,
            file,
            path: path.to_path_buf(),
            mem,
            lay,
            budget,
            generation: 0,
        })
    }

    /// Runs `op` on the layer, spilling to the file whenever it asks, until it answers.
    pub fn apply<R>(
        &mut self,
        mut op: impl FnMut(&mut Layer<'_, 'i, 'a>) -> Result<R, LayerError>,
    ) -> Result<R, LayerFileError> {
        loop {
            let asked = {
                let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
                    .map_err(LayerFileError::Layer)?;
                match op(&mut layer) {
                    Err(LayerError::NeedsSpill { first, count }) => (first, count),
                    other => return other.map_err(LayerFileError::Layer),
                }
            };
            self.spill(asked.0, asked.1)?;
        }
    }

    fn write_at(&self, offset: u64, bytes: &[u8]) -> Result<(), LayerFileError> {
        os::write_all_at(&self.file, bytes, offset)
            .map_err(|e| LayerFileError::Fs(io_error(&self.path, e)))
    }

    /// Orders the writes before it ahead of those after it, without forcing them out (the
    /// image's sync, ADR k7qa).
    fn sync(&self) -> Result<(), LayerFileError> {
        crate::sync_ordered(&self.file).map_err(|e| LayerFileError::Fs(io_error(&self.path, e)))
    }

    fn pages(&self, first: u32, count: u32) -> std::ops::Range<usize> {
        let from = (self.lay.data_off + u64::from(first) * PAGE) as usize;
        from..from + count as usize * PAGE as usize
    }

    /// Spills data pages `first..first + count`, as a write's [`LayerError::NeedsSpill`] asked:
    /// writes them to the file at their offsets and records them as spilled. They lie past every
    /// page the last flush recorded, so no sync is needed; the next flush orders them. Gives the
    /// range of bytes written, which is the same range in memory and in the file, so a caller may
    /// map those pages back from the file.
    pub fn spill(
        &mut self,
        first: u32,
        count: u32,
    ) -> Result<std::ops::Range<u64>, LayerFileError> {
        let range = self.pages(first, count);
        let bytes = self
            .mem
            .as_ref()
            .get(range.clone())
            .ok_or(LayerFileError::Layer(LayerError::Damaged))?;
        self.write_at(range.start as u64, bytes)?;
        let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
            .map_err(LayerFileError::Layer)?;
        layer.spilled(first, count).map_err(LayerFileError::Layer)?;
        Ok(range.start as u64..range.end as u64)
    }

    /// Writes the layer to its file: every page not yet spilled, then the used parts of the
    /// tables, then the header, each step ordered by a sync. Afterwards the file reads as this
    /// layer, whatever happens next. Gives the layer's generation.
    pub fn flush(&mut self) -> Result<u64, LayerFileError> {
        self.flush_tables()?;
        self.sync()?;
        self.write_header()?;
        self.sync()?;
        Ok(self.generation)
    }

    /// Writes the layer to its file as [`LayerFile::flush`] does, with no sync: a reader on this
    /// machine reads the layer at once, and a crash of the machine may leave the file damaged,
    /// which its reader then refuses. For a layer read as soon as it is written and never kept.
    pub fn flush_unsynced(&mut self) -> Result<u64, LayerFileError> {
        self.flush_tables()?;
        self.write_header()?;
        Ok(self.generation)
    }

    fn write_header(&mut self) -> Result<(), LayerFileError> {
        let slot = self.slot(self.generation + 1);
        let header = {
            let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
                .map_err(LayerFileError::Layer)?;
            layer.set_generation(self.generation + 1);
            layer.file_header(slot)
        };
        self.write_at(0, &header)?;
        self.generation += 1;
        Ok(())
    }

    /// The first half of a flush, stopped before the header: what a crash in the middle of a
    /// flush leaves. For crash tests.
    #[doc(hidden)]
    pub fn flush_interrupted(&mut self) -> Result<(), LayerFileError> {
        self.flush_tables()?;
        self.sync()
    }

    fn slot(&self, generation: u64) -> u64 {
        if generation % 2 == 1 {
            self.lay.total
        } else {
            PAGE
        }
    }

    fn flush_tables(&mut self) -> Result<(), LayerFileError> {
        let (used, spilled) = {
            let layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
                .map_err(LayerFileError::Layer)?;
            layer.data_pages()
        };
        let range = self.pages(spilled, used - spilled);
        let bytes = self
            .mem
            .as_ref()
            .get(range)
            .ok_or(LayerFileError::Layer(LayerError::Damaged))?;
        self.write_at(range_start(&self.lay, spilled), bytes)?;
        // Those pages are in the file now, where the tables written next point: they are spilled,
        // so a later write copies them rather than changing what this flush recorded.
        {
            let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
                .map_err(LayerFileError::Layer)?;
            layer
                .spilled(spilled, used - spilled)
                .map_err(LayerFileError::Layer)?;
        }
        let slot = self.slot(self.generation + 1);
        let used = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
            .map_err(LayerFileError::Layer)?
            .used_tables();
        for (off, len) in used {
            let from = (PAGE + off) as usize;
            let bytes = self
                .mem
                .as_ref()
                .get(from..from + len)
                .ok_or(LayerFileError::Layer(LayerError::TooSmall))?;
            self.write_at(slot + off, bytes)?;
        }
        Ok(())
    }

    /// A checkpoint of the layer: a copy of its index, in memory.
    pub fn checkpoint(&mut self) -> Result<Vec<u8>, LayerFileError> {
        let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
            .map_err(LayerFileError::Layer)?;
        let mut out = vec![0u8; layer.checkpoint_len()];
        layer.checkpoint(&mut out).map_err(LayerFileError::Layer)?;
        Ok(out)
    }

    /// Restores a checkpoint of this layer. The file changes at the next flush.
    pub fn rewind(&mut self, checkpoint: &[u8]) -> Result<(), LayerFileError> {
        let mut layer = Layer::reopen(self.mem.as_mut(), self.image, self.budget)
            .map_err(LayerFileError::Layer)?;
        layer.rewind(checkpoint).map_err(LayerFileError::Layer)
    }

    /// The layer's file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The open file the layer is written to, so a caller can map spilled pages back from it.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The memory the layer is kept in, for its other writer (see [`LayerFile::create_in`]).
    pub fn memory_mut(&mut self) -> &mut M {
        &mut self.mem
    }

    /// Where each region of the layer lies, in memory and in the file.
    pub fn layout(&self) -> LayerLayout {
        self.lay
    }
}

/// The memory of a layer opened from its file by mapping it ([`LayerFile::open_mapped`]): a
/// private copy-on-write mapping of the file, so a page costs memory only once the layer writes
/// it, and nothing written in memory reaches the file except by a spill or a flush (ADR 37g4).
pub struct MappedLayer {
    map: memmap2::MmapMut,
}

impl AsRef<[u8]> for MappedLayer {
    fn as_ref(&self) -> &[u8] {
        &self.map
    }
}

impl AsMut<[u8]> for MappedLayer {
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.map
    }
}

/// How a fork's file holds the kept layer's pages ([`LayerFile::fork`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    /// The file system cloned the kept file: the fork shares its blocks, and costs disk only
    /// for what it writes.
    Shared,
    /// The file system refused a clone, and the kept file was copied: the fork may cost as much
    /// disk as the kept file.
    Copied,
}

impl<'i, 'a> LayerFile<'i, 'a, MappedLayer> {
    /// Opens the file of a layer over `image` that a flush wrote, to go on writing it, as
    /// [`LayerFile::open`] does, with its memory a private mapping of the file
    /// ([`MappedLayer`]): no data page is read, so opening takes time and memory that follow the
    /// tables the layer uses, not its pages. Nothing else may change or shorten the file while
    /// it is open.
    pub fn open_mapped(
        path: &Path,
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<LayerFile<'i, 'a, MappedLayer>, LayerFileError> {
        let (file, header) = open_file(path, image)?;
        let lay = header.layout;
        let fs_err = |e| LayerFileError::Fs(io_error(path, e));
        // A mapping past the end of the file faults on its first read: a short file is refused.
        let len = file.metadata().map_err(fs_err)?.len();
        if len < lay.total + lay.tables_len {
            return Err(LayerFileError::Layer(LayerError::Damaged));
        }
        // SAFETY: the mapping is private, so no other writer of the file changes what the layer
        // reads once it has written a page, and this value's own writes to the file are of the
        // bytes the mapping already holds (see ADR 37g4). The file is not shortened while open.
        let map = unsafe {
            memmap2::MmapOptions::new()
                .len(lay.total as usize)
                .map_copy(&file)
        }
        .map_err(fs_err)?;
        let mut mem = MappedLayer { map };
        if header.tables_at != PAGE {
            // The last flush wrote the slot past the data pages, which the mapping does not
            // cover: the used parts of its tables are copied to page 1.
            let used = header
                .used_tables(&mem.map[..PAGE as usize])
                .map_err(LayerFileError::Layer)?;
            for (off, n) in used {
                let at = (PAGE + off) as usize;
                os::read_exact_at(&file, &mut mem.map[at..at + n], header.tables_at + off)
                    .map_err(fs_err)?;
            }
        }
        Layer::resume_file(mem.as_mut(), image, budget).map_err(LayerFileError::Layer)?;
        Ok(LayerFile {
            image,
            file,
            path: path.to_path_buf(),
            mem,
            lay,
            budget,
            generation: header.generation,
        })
    }

    /// Starts a layer at `path` that goes on from the layer kept at `kept`, over `image`: it
    /// holds what `kept`'s last whole flush holds, and from then on the two are apart, so neither
    /// sees what the other writes. Its file is a copy-on-write clone of `kept`'s where the file
    /// system offers one, else a copy, as [`Sharing`] says; its memory is a mapping of that file
    /// ([`LayerFile::open_mapped`]). A file at `path` is replaced, and if the fork fails none is
    /// left there. Nothing may flush the kept layer while it is forked.
    pub fn fork(
        kept: &Path,
        path: &Path,
        image: &'i Image<'a>,
        budget: u32,
    ) -> Result<(LayerFile<'i, 'a, MappedLayer>, Sharing), LayerFileError> {
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".fork");
        let tmp = PathBuf::from(tmp);
        let _ = fs::remove_file(&tmp);
        let sharing = match os::clone_file(kept, &tmp) {
            Ok(()) => Sharing::Shared,
            Err(_) => {
                let _ = fs::remove_file(&tmp);
                if let Err(e) = fs::copy(kept, &tmp) {
                    let _ = fs::remove_file(&tmp);
                    return Err(LayerFileError::Fs(io_error(kept, e)));
                }
                Sharing::Copied
            }
        };
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(LayerFileError::Fs(io_error(path, e)));
        }
        match LayerFile::open_mapped(path, image, budget) {
            Ok(layer) => Ok((layer, sharing)),
            Err(e) => {
                let _ = fs::remove_file(path);
                Err(e)
            }
        }
    }
}

/// The file offset of data page `page`: the same offset as in memory.
fn range_start(lay: &LayerLayout, page: u32) -> u64 {
    lay.data_off + u64::from(page) * PAGE
}

/// Reads a layer's file, to open with `carboy::layer::LayerView`.
pub fn read_layer_file(path: &Path) -> Result<Vec<u8>, FsError> {
    fs::read(path).map_err(|e| io_error(path, e))
}
