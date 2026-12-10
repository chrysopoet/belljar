//! `mmap` of a file (ADR 0026): a read-only mapping of an image file is the file's own bytes in the
//! image, with no copy; any other mapping of a file is a copy in anonymous pages of the arena.

use carboy::layer::LayerView;

use crate::heap::{PAGE, map, prot};
use crate::{Access, Memory, Sentry, Slot, errno};

/// `PROT_EXEC`, refused on a file until dynamic programs need it.
const PROT_EXEC: u64 = 4;

/// What a mapping of a file is made from.
enum Source<'a> {
    /// The file's bytes in the image, unchanged.
    Image(&'a [u8]),
    /// A file of a world whose layer has changed: read through the layer, by its descriptor.
    Layer,
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// `mmap` of the file `fd` at `offset`, `len` long.
    pub(crate) fn file_mmap(
        &mut self,
        len: u64,
        prot_bits: u64,
        flags: u64,
        fd: u64,
        offset: u64,
    ) -> Result<u64, i64> {
        if len == 0 || offset % PAGE != 0 || flags & (map::PRIVATE | map::SHARED) == 0 {
            return Err(errno::EINVAL);
        }
        if flags & map::FIXED != 0 || prot_bits & PROT_EXEC != 0 {
            return Err(errno::ENOSYS);
        }
        let (number, source) = match self.slot(fd)? {
            Slot::File { number, data, .. } => (number, Source::Image(data)),
            Slot::Node { folder: true, .. } | Slot::Folder { .. } => return Err(errno::ENODEV),
            Slot::Node { read: false, .. } => return Err(errno::EACCES),
            Slot::Node {
                number, image_data, ..
            } => match image_data.filter(|_| self.changes == 0) {
                Some(data) => (number, Source::Image(data)),
                None => (number, Source::Layer),
            },
        };
        if number < self.image.number_space() {
            self.reads.record(Access::Read, number);
        }
        if prot_bits & prot::WRITE == 0 {
            if let Source::Image(data) = source {
                if let Some(addr) = self.image_pages(data, offset, len) {
                    return Ok(addr);
                }
            }
        }
        self.copy_mapping(fd, source, offset, len)
    }

    /// The address of the file's bytes from `offset`, `len` long, in the image, when the mapping
    /// shows there what Linux shows: the file starts on a page, the mapping ends within its last
    /// page, and the rest of that page is zero.
    fn image_pages(&self, data: &[u8], offset: u64, len: u64) -> Option<u64> {
        let start = self.mem.image_address(data)?;
        let size = data.len() as u64;
        let last = size.checked_add(PAGE - 1)? / PAGE * PAGE;
        if start % PAGE != 0 || offset.checked_add(len)? > last {
            return None;
        }
        let tail = self.mem.bytes(start + size, (last - size) as usize)?;
        tail.iter().all(|&b| b == 0).then_some(start + offset)
    }

    /// A copy of the file's bytes from `offset` in fresh anonymous pages, `len` long; past the
    /// file's end they read as zero, as the arena hands every page out zeroed.
    fn copy_mapping(
        &mut self,
        fd: u64,
        source: Source<'a>,
        offset: u64,
        len: u64,
    ) -> Result<u64, i64> {
        let addr = self.heap.mmap(
            &mut self.mem,
            len,
            prot::READ | prot::WRITE,
            map::PRIVATE | map::ANONYMOUS,
        )?;
        match source {
            Source::Image(data) => {
                let from = usize::try_from(offset)
                    .unwrap_or(usize::MAX)
                    .min(data.len());
                let n = (data.len() - from).min(len as usize);
                let out = self.mem.bytes_mut(addr, n).ok_or(errno::EFAULT)?;
                out.copy_from_slice(&data[from..from + n]);
            }
            Source::Layer => {
                let mut path = crate::layer::PathBuf::root();
                self.node(fd, &mut path)?;
                let zone = self.layer.as_ref().ok_or(errno::EBADF)?;
                let view = LayerView::open(zone.mem, &self.image).map_err(|_| errno::EIO)?;
                let out = self
                    .mem
                    .bytes_mut(addr, len as usize)
                    .ok_or(errno::EFAULT)?;
                view.read_at(path.as_bytes(), offset, out)
                    .map_err(crate::layer::layer_errno)?;
            }
        }
        Ok(addr)
    }

    /// Whether `[addr, addr + len)` lies in the image: a mapping `file_mmap` gave from it.
    pub(crate) fn in_image(&self, addr: u64, len: u64) -> bool {
        self.mem
            .image_span()
            .is_some_and(|(lo, hi)| addr >= lo && addr.checked_add(len).is_some_and(|e| e <= hi))
    }
}
