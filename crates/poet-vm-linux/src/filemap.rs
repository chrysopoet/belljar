//! `mmap` of a file: a read-only mapping of an image file is the file's own bytes in the
//! image, with no copy. A private mapping of an image file anywhere else, such as a dynamic
//! loader's segment at a fixed address, names the image's pages there, when the memory
//! can. Any other mapping of a file is a copy in anonymous pages of the arena.

use poet_vm_image::layer::LayerView;

use crate::heap::{PAGE, map, prot};
use crate::{Access, Memory, Sentry, Slot, errno};

/// What a mapping of a file is made from.
enum Source<'a> {
    /// The file's bytes in the image, unchanged.
    Image(&'a [u8]),
    /// A file of a world whose layer has changed: read through the layer, by its descriptor.
    Layer,
}

/// Parameters for copying or naming a file's bytes into anonymous pages.
struct CopyRequest {
    offset: u64,
    len: u64,
    place: Option<(u64, bool)>,
    named: bool,
    prot_bits: u64,
    no_write: bool,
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
        if len == 0 || !offset.is_multiple_of(PAGE) || flags & (map::PRIVATE | map::SHARED) == 0 {
            return Err(errno::EINVAL);
        }
        if prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        let fixed = flags & (map::FIXED | map::FIXED_NOREPLACE) != 0;
        let shared_write = flags & map::SHARED != 0 && prot_bits & prot::WRITE != 0;
        let (number, source, writable) = match self.slot(fd)? {
            // A file opened to read alone, as every file of a sealed world is, cannot be written
            // through a shared mapping.
            Slot::File { .. } | Slot::Node { write: false, .. } if shared_write => {
                return Err(errno::EACCES);
            }
            Slot::Device {
                device: crate::device::Device::Zero,
                write,
            } => {
                if shared_write && !write {
                    return Err(errno::EACCES);
                }
                if fixed && self.in_image(addr, len) {
                    return Err(errno::ENOSYS);
                }
                let place = fixed.then_some((addr, flags & map::FIXED != 0));
                let at = match place {
                    Some((at, replace)) => self.heap.take_at(&mut self.mem, at, len, replace)?,
                    None => self.heap.mmap(
                        &mut self.mem,
                        0,
                        len,
                        prot::READ | prot::WRITE,
                        map::PRIVATE | map::ANONYMOUS,
                    )?,
                };
                let span = crate::heap::page_span(len).ok_or(errno::ENOMEM)?;
                let no_write = flags & map::SHARED != 0 && !write;
                self.heap
                    .set_span_prot_flags(at, span, prot_bits, no_write)?;
                self.mem.protect(at, span, prot_bits).ok_or(errno::ENOMEM)?;
                return Ok(at);
            }
            Slot::File { number, .. } => (number, Source::Image(self.image_bytes(number)?), false),
            Slot::Node { folder: true, .. }
            | Slot::Folder { .. }
            | Slot::Device { .. }
            | Slot::Proc { .. }
            | Slot::Stream(_)
            | Slot::Pipe { .. }
            | Slot::Socket { .. }
            | Slot::Link { .. }
            | Slot::Event(_)
            | Slot::Epoll(_)
            | Slot::Inotify(_)
            | Slot::Pty { .. } => {
                return Err(errno::ENODEV);
            }
            Slot::Node { read: false, .. } => return Err(errno::EACCES),
            Slot::Node {
                number,
                image,
                write,
                ..
            } => match image && self.changes == 0 {
                true => (number, Source::Image(self.image_bytes(number)?), write),
                // The layer has changes, but maybe none to this file.
                false => {
                    let mut path = crate::layer::PathBuf::root();
                    self.node(fd, &mut path)?;
                    match self.find_image_bytes_at(path.as_bytes())? {
                        Some(data) => (number, Source::Image(data), write),
                        None => (number, Source::Layer, write),
                    }
                }
            },
        };
        if number < self.image.number_space() {
            self.reads.record(Access::Read, number);
        }
        if prot_bits & prot::WRITE == 0
            && prot_bits != 0
            && let Source::Image(data) = source
            && let Some(at) = self.image_pages(data, offset, len)
        {
            // A fixed mapping where the image already shows these bytes is that mapping.
            if !fixed || at == addr {
                crate::counts::add(crate::counts::IMAGE_MAPPINGS, 1);
                return Ok(at);
            }
        }
        if fixed && self.in_image(addr, len) {
            // The image's pages cannot hold other bytes: the image is read-only to the program.
            return Err(errno::ENOSYS);
        }
        let place = fixed.then_some((addr, flags & map::FIXED != 0));
        // A shared mapping that may be written is a copy, whose writes are written back to the
        // file (`shared`).
        let at = self.copy_mapping(
            fd,
            source,
            CopyRequest {
                offset,
                len,
                place,
                named: !shared_write,
                prot_bits,
                no_write: flags & map::SHARED != 0 && !writable,
            },
        )?;
        if shared_write {
            let d = self.desc_index(fd).ok_or(errno::EBADF)?;
            if let Err(e) = self.add_shared(d, at, len, offset) {
                self.heap.munmap(&mut self.mem, at, len);
                return Err(e);
            }
        }
        Ok(at)
    }

    /// The file's start in the image and the end of its last page, when the image shows the file
    /// as Linux maps it: the file starts on a page, and the rest of its last page is zero.
    fn image_file(&self, data: &[u8]) -> Option<(u64, u64)> {
        let start = self.mem.image_address(data)?;
        let size = data.len() as u64;
        let last = size.checked_add(PAGE - 1)? / PAGE * PAGE;
        if start % PAGE != 0 {
            return None;
        }
        let tail = self.mem.bytes(start + size, (last - size) as usize)?;
        tail.iter().all(|&b| b == 0).then_some((start, last))
    }

    /// The address of the file's bytes from `offset`, `len` long, in the image, when the mapping
    /// shows there what Linux shows: the image shows the file (`image_file`), and the mapping ends
    /// within its last page.
    fn image_pages(&self, data: &[u8], offset: u64, len: u64) -> Option<u64> {
        let (start, last) = self.image_file(data)?;
        (offset.checked_add(len)? <= last).then_some(start + offset)
    }

    /// Names the file's pages from `offset` at `addr`, whose `len` bytes the heap has just handed
    /// out zeroed: the pages up to the file's last are the image's, and the rest stay zero
    ///. `None` when the image does not show the file, or the memory cannot name pages.
    fn name_pages(&mut self, data: &[u8], addr: u64, offset: u64, len: u64) -> Option<()> {
        let (start, last) = self.image_file(data)?;
        let span = len.checked_add(PAGE - 1)? / PAGE * PAGE;
        let n = last.saturating_sub(offset).min(span);
        if n == 0 {
            return Some(());
        }
        self.mem.map_image(addr, start.checked_add(offset)?, n)
    }

    /// The file's bytes from `offset` in fresh anonymous pages, `len` long; past the file's end
    /// they read as zero, as the arena hands every page out zeroed. With `named`, an image file's
    /// pages are named there when the memory can, and copied otherwise. `place` is the
    /// fixed address and whether it replaces what is there, or `None` for any free pages.
    fn copy_mapping(&mut self, fd: u64, source: Source<'a>, req: CopyRequest) -> Result<u64, i64> {
        let CopyRequest {
            offset,
            len,
            place,
            named,
            prot_bits,
            no_write,
        } = req;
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
        let span = crate::heap::page_span(len).ok_or(errno::ENOMEM)?;
        match source {
            Source::Image(data)
                if named && {
                    let span = crate::counts::span(crate::counts::IMAGE_NAMED_TICKS);
                    let ok = self.name_pages(data, addr, offset, len).is_some();
                    if ok {
                        crate::counts::add(crate::counts::IMAGE_NAMED, 1);
                        crate::counts::add(crate::counts::IMAGE_NAMED_BYTES, len);
                    }
                    drop(span);
                    ok
                } =>
            {
                self.heap
                    .set_span_prot_flags(addr, span, prot_bits, no_write)?;
                self.mem
                    .protect(addr, span, prot_bits)
                    .ok_or(errno::ENOMEM)?;
                return Ok(addr);
            }
            Source::Image(data) => {
                use crate::counts::{
                    IMAGE_COPIES, IMAGE_COPIES_FIXED, IMAGE_COPIES_PLACED, IMAGE_COPY_BYTES,
                };
                crate::counts::add(IMAGE_COPIES, 1);
                crate::counts::add(IMAGE_COPY_BYTES, len);
                crate::counts::add(
                    if place.is_some() {
                        IMAGE_COPIES_FIXED
                    } else {
                        IMAGE_COPIES_PLACED
                    },
                    1,
                );
                let from = usize::try_from(offset)
                    .unwrap_or(usize::MAX)
                    .min(data.len());
                let n = (data.len() - from).min(len as usize);
                let out = self.mem.bytes_mut(addr, n).ok_or(errno::EFAULT)?;
                out.copy_from_slice(&data[from..from + n]);
            }
            Source::Layer => {
                crate::counts::add(crate::counts::LAYER_COPIES, 1);
                crate::counts::add(crate::counts::LAYER_COPY_BYTES, len);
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
        if prot_bits & prot::EXEC != 0 {
            self.mem.sync_code(addr, len as usize);
        }
        self.heap
            .set_span_prot_flags(addr, span, prot_bits, no_write)?;
        self.mem
            .protect(addr, span, prot_bits)
            .ok_or(errno::ENOMEM)?;
        Ok(addr)
    }

    /// Whether `[addr, addr + len)` lies in the image: a mapping `file_mmap` gave from it.
    pub(crate) fn in_image(&self, addr: u64, len: u64) -> bool {
        self.mem
            .image_span()
            .is_some_and(|(lo, hi)| addr >= lo && addr.checked_add(len).is_some_and(|e| e <= hi))
    }
}
