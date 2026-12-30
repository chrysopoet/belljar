//! A checked extent file holds one flushed layer and the indexes frozen by its writer.
use super::{FileHeader, Layer, LayerError, LayerFile, LayerFileError, MappedLayer};
use crate::{ExtentFile, os};
use belljar_image::{Image, PAGE};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A private writer with ordered checkpoints. Keep the backing file exclusive.
pub struct Recording<'i, 'a> {
    layer: LayerFile<'i, 'a>,
    checkpoints: Vec<Vec<u8>>,
    flushed: bool,
}

impl<'i, 'a> Recording<'i, 'a> {
    /// Start recording a layer, retaining its backing file for recovery.
    pub fn new(layer: LayerFile<'i, 'a>) -> Self {
        Self {
            layer,
            checkpoints: Vec::new(),
            flushed: false,
        }
    }

    /// Apply an operation, with the same spill retry contract as [`LayerFile::apply`].
    pub fn apply<R>(
        &mut self,
        op: impl FnMut(&mut Layer<'_, 'i, 'a>) -> Result<R, LayerError>,
    ) -> Result<R, LayerFileError> {
        self.flushed = false;
        self.layer.apply(op)
    }

    /// Freeze the current index and return its zero-based position.
    pub fn checkpoint(&mut self) -> Result<usize, LayerFileError> {
        let index = self.checkpoints.len();
        self.flushed = false;
        self.checkpoints.push(self.layer.checkpoint()?);
        Ok(index)
    }

    /// Flush and publish a single immutable file in a trusted, existing folder.
    /// Identical archives share one name. The private working file remains caller-owned.
    pub fn keep(&mut self, store: &Path) -> io::Result<[u8; 32]> {
        if !self.flushed {
            self.layer.flush().map_err(io::Error::other)?;
            self.flushed = true;
        }
        let file = File::open(self.layer.path())?;
        let mut head = vec![0; PAGE as usize];
        os::read_exact_at(&file, &mut head, 0)?;
        let h = FileHeader::read(&head, self.layer.image).map_err(invalid)?;
        let mut tables = vec![0; h.layout.tables_len as usize];
        os::read_exact_at(&file, &mut tables, h.tables_at)?;
        let mut data = vec![0; h.data_pages as usize * PAGE as usize];
        os::read_exact_at(&file, &mut data, h.layout.data_off)?;
        let mut rows = vec![(0, head.as_slice()), (1, &tables), (2, &data)];
        for (i, cp) in self.checkpoints.iter().enumerate() {
            rows.push((i as u64 + 3, cp));
        }
        let stage = Stage::new(store)?;
        let temp = stage.0.join("archive");
        let archive = ExtentFile::write(&temp, &rows).map_err(io::Error::other)?;
        let id = archive.digest();
        let target = name(store, id);
        match fs::hard_link(&temp, &target) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                checked(store, id)?;
            }
            Err(e) => return Err(e),
        }
        Ok(id)
    }
}

fn name(store: &Path, id: [u8; 32]) -> PathBuf {
    store.join(id.map(|byte| format!("{byte:02x}")).join(""))
}

fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, error)
}

fn checked(store: &Path, id: [u8; 32]) -> io::Result<ExtentFile> {
    let path = name(store, id);
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("expected a regular archive"));
    }
    let file = ExtentFile::open(&path).map_err(invalid)?;
    if file.digest() != id {
        return Err(invalid("archive identity changed"));
    }
    Ok(file)
}

struct Stage(PathBuf);

impl Stage {
    fn new(store: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = store.join(format!(".keep-{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("archive"));
        let _ = fs::remove_dir(&self.0);
    }
}

/// Check an archive and resume its latest state or a numbered checkpoint.
/// Give a fresh private destination outside the trusted archive directory.
/// Nothing may modify either file during recovery or the copy while mapped.
pub fn resume_kept<'i, 'a>(
    store: &Path,
    id: [u8; 32],
    checkpoint: Option<usize>,
    path: &Path,
    image: &'i Image<'a>,
    budget: u32,
) -> io::Result<LayerFile<'i, 'a, MappedLayer>> {
    let archive = checked(store, id)?;
    let table = archive.extents();
    let get = |i: usize| {
        let row = table.iter().nth(i).filter(|e| e.name == i as u64);
        archive
            .read(row.ok_or_else(|| invalid("missing extent"))?)
            .map_err(invalid)
    };
    let head = get(0)?;
    let h = FileHeader::read(&head, image).map_err(invalid)?;
    let tables = get(1)?;
    let data = get(2)?;
    if head.len() as u64 != PAGE
        || tables.len() as u64 != h.layout.tables_len
        || data.len() as u64 != u64::from(h.data_pages) * PAGE
    {
        return Err(invalid("inconsistent layer extents"));
    }
    let cp = checkpoint
        .map(|i| {
            get(i
                .checked_add(3)
                .ok_or_else(|| invalid("checkpoint index"))?)
        })
        .transpose()?;
    let file = File::create_new(path)?;
    let restore = move || {
        let len = h
            .layout
            .total
            .checked_add(h.layout.tables_len)
            .ok_or_else(|| invalid("layer length overflow"))?;
        file.set_len(len)?;
        os::write_all_at(&file, &head, 0)?;
        os::write_all_at(&file, &tables, h.tables_at)?;
        os::write_all_at(&file, &data, h.layout.data_off)?;
        file.sync_all()?;
        drop(file);
        let mut layer = LayerFile::open_mapped(path, image, budget).map_err(invalid)?;
        if let Some(cp) = cp {
            layer.rewind(&cp).map_err(invalid)?;
            layer.flush().map_err(io::Error::other)?;
        }
        Ok(layer)
    };
    let result = restore();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
