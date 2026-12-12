//! `mmap` of a file (ADR 0026): a read-only mapping of an image file is the file's own bytes in the
//! image, with no copy; any other mapping of a file is a copy in anonymous pages of the arena. A
//! mapping at a fixed address, as a dynamic loader makes, is a copy at that address (ADR 0027).

use carboy::layer::LayerView;

use crate::heap::{PAGE, map, prot};
use crate::{Access, Memory, Sentry, Slot, errno};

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
        addr: u64,
        len: u64,
        prot_bits: u64,
        flags: u64,
        fd: u64,
        offset: u64,
    ) -> Result<u64, i64> {
        if len == 0 || offset % PAGE != 0 || flags & (map::PRIVATE | map::SHARED) == 0 {
            return Err(errno::EINVAL);
        }
        if prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        let fixed = flags & (map::FIXED | map::FIXED_NOREPLACE) != 0;
        let (number, source) = match self.slot(fd)? {
            Slot::File { number, .. } => (number, Source::Image(self.image_bytes(number)?)),
            Slot::Node { folder: true, .. }
            | Slot::Folder { .. }
            | Slot::Device(_)
            | Slot::Proc { .. }
            | Slot::Stream(_)
            | Slot::Pipe { .. }
            | Slot::Socket { .. }
            | Slot::Event(_)
            | Slot::Epoll(_)
            | Slot::Inotify(_) => {
                return Err(errno::ENODEV);
            }
            Slot::Node { read: false, .. } => return Err(errno::EACCES),
            Slot::Node { number, image, .. } => match image && self.changes == 0 {
                true => (number, Source::Image(self.image_bytes(number)?)),
                // The layer has changes, but maybe none to this file (ADR 0052).
                false => {
                    let mut path = crate::layer::PathBuf::root();
                    self.node(fd, &mut path)?;
                    match self.find_image_bytes_at(path.as_bytes())? {
                        Some(data) => (number, Source::Image(data)),
                        None => (number, Source::Layer),
                    }
                }
            },
        };
        if number < self.image.number_space() {
            self.reads.record(Access::Read, number);
        }
        if prot_bits & prot::WRITE == 0 {
            if let Source::Image(data) = source {
                if let Some(at) = self.image_pages(data, offset, len) {
                    // A fixed mapping where the image already shows these bytes is that mapping.
                    if !fixed || at == addr {
                        return Ok(at);
                    }
                }
            }
        }
        if fixed && self.in_image(addr, len) {
            // The image's pages cannot hold other bytes: the image is read-only to the program.
            return Err(errno::ENOSYS);
        }
        let place = fixed.then_some((addr, flags & map::FIXED != 0));
        self.copy_mapping(fd, source, offset, len, place)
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
    /// file's end they read as zero, as the arena hands every page out zeroed. `place` is the
    /// fixed address and whether it replaces what is there, or `None` for any free pages.
    fn copy_mapping(
        &mut self,
        fd: u64,
        source: Source<'a>,
        offset: u64,
        len: u64,
        place: Option<(u64, bool)>,
    ) -> Result<u64, i64> {
        let addr = match place {
            Some((at, replace)) => self.heap.take_at(&mut self.mem, at, len, replace)?,
            None => self.heap.mmap(
                &mut self.mem,
                0,
                len,
                prot::READ | prot::WRITE,
                map::PRIVATE | map::ANONYMOUS,
            )?,
        };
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
        // A loader runs the code it maps; protections are not enforced, so every copy is made
        // safe to run, on pages that may have held other code (ADR 0032).
        self.mem.sync_code(addr, len as usize);
        Ok(addr)
    }

    /// Whether `[addr, addr + len)` lies in the image: a mapping `file_mmap` gave from it.
    pub(crate) fn in_image(&self, addr: u64, len: u64) -> bool {
        self.mem
            .image_span()
            .is_some_and(|(lo, hi)| addr >= lo && addr.checked_add(len).is_some_and(|e| e <= hi))
    }
}
