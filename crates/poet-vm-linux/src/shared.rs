//! Shared writable mappings of a file of the layer. Such a mapping is a copy of the file's bytes
//! in the program's anonymous pages, as every mapping that cannot name the image's pages is; what
//! the program writes there reaches the file when the mapping is written back: at `munmap` or a
//! fixed mapping over it, at `msync`, and before the process's memory goes at `execve` or its
//! end. A table of the mappings, each with its address space, its range, the file's offset and
//! the description it maps, which it holds open.

use poet_vm_image::layer::Layer;

use crate::layer::{Flow, PATH_UNKNOWN, PathBuf};
use crate::{Memory, Sentry, Slot, Step, errno, heap::PAGE, nr};

/// The most shared writable file mappings of a world at once.
pub(crate) const MAX_SHARED: usize = 16;

/// One shared writable mapping of a file.
#[derive(Clone, Copy, Default)]
pub(crate) struct SharedMap {
    /// Whether the entry is in use.
    used: bool,
    /// The address space it is in: its index in the process table's spaces.
    space: u8,
    /// The description it maps, held open while the mapping lives.
    desc: u16,
    /// Its range in the program's memory, whole pages.
    addr: u64,
    len: u64,
    /// The file's offset at `addr`.
    offset: u64,
}

/// The table of shared writable file mappings.
#[derive(Default)]
pub(crate) struct Shared {
    maps: [SharedMap; MAX_SHARED],
    /// How many entries are in use: a world with none pays one test a call.
    count: usize,
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// Records the shared writable mapping at `[addr, addr + len)` of description `desc` from
    /// `offset`, holding the description open. `ENOMEM` when the table is full.
    pub(crate) fn add_shared(
        &mut self,
        desc: usize,
        addr: u64,
        len: u64,
        offset: u64,
    ) -> Result<(), i64> {
        let space = self.procs.procs[self.procs.cur].space;
        let len = len.div_ceil(PAGE) * PAGE;
        let free = self
            .shared
            .maps
            .iter()
            .position(|m| !m.used)
            .ok_or(errno::ENOMEM)?;
        self.shared.maps[free] = SharedMap {
            used: true,
            space,
            desc: desc as u16,
            addr,
            len,
            offset,
        };
        self.shared.count += 1;
        self.hold_desc(desc);
        Ok(())
    }

    /// Writes back what the calls that end or move a shared writable mapping need first, before
    /// the call goes on as ever: `None` then. `Some` answers the call: a spill of the layer, made
    /// again once the host has spilled, or `msync`'s answer.
    pub(crate) fn shared_before(&mut self, nr: u64, a: [u64; 6]) -> Option<Step> {
        if self.shared.count == 0 {
            return None;
        }
        let whole = (0, u64::MAX);
        let (range, forget) = match nr {
            nr::MUNMAP => {
                if !a[0].is_multiple_of(PAGE) || a[1] == 0 {
                    return None;
                }
                let span = crate::heap::page_span(a[1])?;
                ((a[0], a[0].saturating_add(span)), true)
            }
            nr::MMAP if a[3] & crate::heap::map::FIXED != 0 => {
                if !a[0].is_multiple_of(PAGE) || a[1] == 0 {
                    return None;
                }
                let span = crate::heap::page_span(a[1])?;
                ((a[0], a[0].saturating_add(span)), true)
            }
            nr::MSYNC => {
                if !a[0].is_multiple_of(PAGE) {
                    return Some(Step::Return(-errno::EINVAL));
                }
                let Some(span) = crate::heap::page_span(a[1]) else {
                    return Some(Step::Return(-errno::ENOMEM));
                };
                ((a[0], a[0].saturating_add(span)), false)
            }
            // The whole space, before its memory goes; the entries go with it.
            nr::EXECVE | nr::EXECVEAT | nr::EXIT_GROUP if self.space_alone() => (whole, false),
            nr::EXIT if self.space_alone() && self.process_threads() <= 1 => (whole, false),
            // A mapping that moves would leave its entry behind.
            nr::MREMAP
                if self.shared_meets(
                    a[0],
                    a[0].saturating_add(crate::heap::page_span(a[1]).unwrap_or(a[1])),
                ) =>
            {
                return Some(Step::Return(-errno::ENOSYS));
            }
            _ => return None,
        };
        let exiting = matches!(nr, nr::EXIT_GROUP | nr::EXIT);
        if let Err(flow) = self.write_back(range, forget) {
            return match flow {
                Flow::Spill { first, count } => Some(Step::Spill { first, count }),
                Flow::Err(_) | Flow::Fifo(_) if exiting => None,
                Flow::Err(e) => Some(Step::Return(-e)),
                // A write-back opens nothing.
                Flow::Fifo(_) => Some(Step::Return(-errno::EIO)),
            };
        }
        match nr {
            nr::MSYNC if !a[0].is_multiple_of(PAGE) => Some(Step::Return(-errno::EINVAL)),
            nr::MSYNC if !self.heap.covers(a[0], a[1].max(1)) => Some(Step::Return(-errno::ENOMEM)),
            nr::MSYNC => Some(Step::Return(0)),
            _ => None,
        }
    }

    /// Forgets the entries of the calling process's space, whose memory goes now, and lets go of
    /// their descriptions. Nothing is written: `shared_before` wrote them back at the call.
    pub(crate) fn forget_shared_space(&mut self) {
        if self.shared.count == 0 {
            return;
        }
        let space = self.procs.procs[self.procs.cur].space;
        for i in 0..MAX_SHARED {
            let m = self.shared.maps[i];
            if m.used && m.space == space {
                self.drop_shared(i);
            }
        }
    }

    /// Whether the calling process is the only one in its address space.
    fn space_alone(&self) -> bool {
        let space = usize::from(self.procs.procs[self.procs.cur].space);
        self.procs.spaces[space].users <= 1
    }

    /// Whether a shared mapping of the calling space meets `[lo, hi)`.
    fn shared_meets(&self, lo: u64, hi: u64) -> bool {
        let space = self.procs.procs[self.procs.cur].space;
        self.shared
            .maps
            .iter()
            .any(|m| m.used && m.space == space && m.addr < hi && lo < m.addr + m.len)
    }

    /// Writes the bytes of every shared mapping of the calling space within `[lo, hi)` to its
    /// file, up to the file's size, as Linux keeps no byte past it. With `forget`, the part of
    /// each mapping within the range then leaves the table. A spill changes no entry, so the call
    /// made again writes the same bytes.
    fn write_back(&mut self, (lo, hi): (u64, u64), forget: bool) -> Result<(), Flow> {
        let space = self.procs.procs[self.procs.cur].space;
        for i in 0..MAX_SHARED {
            let m = self.shared.maps[i];
            if !m.used || m.space != space || m.addr >= hi || lo >= m.addr + m.len {
                continue;
            }
            let (from, to) = (m.addr.max(lo), (m.addr + m.len).min(hi));
            self.write_piece(m, from, to)?;
        }
        if forget {
            self.cut_shared(space, lo, hi);
        }
        Ok(())
    }

    /// Writes `[from, to)` of mapping `m` to its file, a megabyte a write.
    fn write_piece(&mut self, m: SharedMap, from: u64, to: u64) -> Result<(), Flow> {
        let mut path = PathBuf::root();
        let Some(Slot::Node {
            path: len, number, ..
        }) = self.desc_at(usize::from(m.desc)).map(|d| d.slot)
        else {
            return Err(Flow::Err(errno::EBADF));
        };
        if len == PATH_UNKNOWN {
            crate::layer::image_path(&self.image, number, &mut path)?;
        } else {
            self.desc_path(usize::from(m.desc), len, &mut path)?;
        }
        let size = match self.view()?.stat(path.as_bytes()) {
            Ok(st) => st.size,
            Err(e) if matches!(crate::layer::layer_errno(e), errno::ENOENT | errno::ENOTDIR) => {
                return Ok(());
            }
            Err(e) => return Err(Flow::Err(crate::layer::layer_errno(e))),
        };
        let file_end = m.addr + size.saturating_sub(m.offset);
        let (mut at, end) = (from, to.min(file_end));
        let now = self.clock_ns();
        while at < end {
            let n = (end - at).min(crate::layer::MAX_WRITE as u64);
            let zone = self.layer.as_mut().ok_or(Flow::Err(errno::EROFS))?;
            let data = self
                .mem
                .bytes(at, n as usize)
                .ok_or(Flow::Err(errno::EFAULT))?;
            let mut layer = Layer::reopen(zone.mem, &self.image, zone.budget)
                .map_err(|_| Flow::Err(errno::EIO))?;
            layer.write(path.as_bytes(), m.offset + (at - m.addr), data, now)?;
            self.changes += 1;
            at += n;
        }
        Ok(())
    }

    /// Takes `[lo, hi)` out of the space's entries: an entry within it goes, one that it meets at
    /// an end is cut, and one that it splits becomes two, or goes when the table is full.
    fn cut_shared(&mut self, space: u8, lo: u64, hi: u64) {
        for i in 0..MAX_SHARED {
            let m = self.shared.maps[i];
            let end = m.addr + m.len;
            if !m.used || m.space != space || m.addr >= hi || lo >= end {
                continue;
            }
            let (keep_low, keep_high) = (m.addr < lo, hi < end);
            match (keep_low, keep_high) {
                (false, false) => self.drop_shared(i),
                (true, false) => self.shared.maps[i].len = lo - m.addr,
                (false, true) => {
                    self.shared.maps[i].addr = hi;
                    self.shared.maps[i].len = end - hi;
                    self.shared.maps[i].offset = m.offset + (hi - m.addr);
                }
                (true, true) => {
                    self.shared.maps[i].len = lo - m.addr;
                    let high = SharedMap {
                        addr: hi,
                        len: end - hi,
                        offset: m.offset + (hi - m.addr),
                        ..m
                    };
                    // With the table full, the high part was written back already, and is the
                    // program's own copy from here.
                    if let Some(free) = self.shared.maps.iter().position(|e| !e.used) {
                        self.shared.maps[free] = high;
                        self.shared.count += 1;
                        self.hold_desc(usize::from(m.desc));
                    }
                }
            }
        }
    }

    /// Removes entry `i` and lets go of its description.
    fn drop_shared(&mut self, i: usize) {
        let desc = usize::from(self.shared.maps[i].desc);
        self.shared.maps[i] = SharedMap::default();
        self.shared.count -= 1;
        self.release_desc(desc);
    }
}
