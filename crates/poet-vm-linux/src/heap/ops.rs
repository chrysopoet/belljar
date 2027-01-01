//! Virtual-memory syscalls (`brk`, `mmap`, `munmap`, `mremap`, `mprotect`, `madvise`) on [`Heap`].

use crate::Memory;
use crate::errno;

use super::{BLOCK, Heap, MAX_SPANS, NO_WRITE, PAGE, advice, map, page_span, prot, remap};

impl Heap {
    /// `brk`: moves the program break to `addr` if it can, and gives the break as it is after.
    /// `addr` 0, below the base, or past the limit gives the break unchanged.
    pub fn brk(&mut self, mem: &mut impl Memory, addr: u64) -> u64 {
        if addr == 0 || addr < self.base || addr > self.brk_limit {
            return self.brk;
        }
        let new_end = addr.div_ceil(PAGE) * PAGE;
        let old_end = self.brk_end();
        if new_end > old_end {
            let over = self.spans[..self.count]
                .iter()
                .any(|s| s.start() < new_end && old_end < s.end());
            if over || mem.zero(old_end, (new_end - old_end) as usize).is_none() {
                return self.brk;
            }
            self.brk = addr;
        } else {
            self.brk = addr;
            if new_end < old_end {
                self.release_unused(mem, new_end, old_end);
            }
        }
        self.brk
    }

    /// `mmap` of anonymous memory: private, in the window, its pages zero.
    pub fn mmap(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        prot_bits: u64,
        flags: u64,
    ) -> Result<u64, i64> {
        if flags & map::SHARED != 0 {
            return Err(errno::ENOSYS);
        }
        if flags & map::ANONYMOUS == 0 {
            return Err(errno::ENODEV);
        }
        if flags & map::PRIVATE == 0 || len == 0 || prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        if flags & (map::FIXED | map::FIXED_NOREPLACE) != 0 {
            return self.take_at_prot(mem, addr, len, flags & map::FIXED != 0, prot_bits);
        }
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        let mut at = self.find(span).ok_or(errno::ENOMEM)?;
        if mem.align_large_mappings() && span >= BLOCK / 2 && self.count + 1 < MAX_SPANS {
            let aligned = at / BLOCK * BLOCK;
            if aligned >= self.lo.max(self.brk_end()) && !self.in_use(aligned, at + span) {
                at = aligned;
            }
        }
        mem.zero(at, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(at, at + span, prot_bits as u8)?;
        if mem.protect(at, span, prot_bits).is_none() {
            let _ = self.remove(at, at + span);
            return Err(errno::ENOMEM);
        }
        Ok(at)
    }

    /// Maps `len` bytes at `addr`, in the window, with read-write protection: with `replace`,
    /// over what was there; without it, `EEXIST` if anything is.
    pub fn take_at(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        replace: bool,
    ) -> Result<u64, i64> {
        self.take_at_prot(mem, addr, len, replace, prot::READ | prot::WRITE)
    }

    /// Maps `len` bytes at `addr`, in the window, with `prot_bits`.
    pub fn take_at_prot(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        len: u64,
        replace: bool,
        prot_bits: u64,
    ) -> Result<u64, i64> {
        if !addr.is_multiple_of(PAGE) || len == 0 || prot_bits & !prot::ALL != 0 {
            return Err(errno::EINVAL);
        }
        let span = page_span(len).ok_or(errno::ENOMEM)?;
        let end = addr.checked_add(span).ok_or(errno::ENOMEM)?;
        if addr < self.lo.max(self.brk_end()) || end > self.hi {
            return Err(errno::ENOMEM);
        }
        if !replace && self.in_use(addr, end) {
            return Err(errno::EEXIST);
        }
        if !self.can_reprotect(addr, end, prot_bits as u8) {
            return Err(errno::ENOMEM);
        }
        self.remove(addr, end)?;
        mem.zero(addr, span as usize).ok_or(errno::ENOMEM)?;
        self.insert(addr, end, prot_bits as u8)?;
        if mem.protect(addr, span, prot_bits).is_none() {
            let _ = self.remove(addr, end);
            return Err(errno::ENOMEM);
        }
        Ok(addr)
    }

    /// `munmap`: the range is no longer mapped, and blocks nothing maps go back to the memory.
    pub fn munmap(&mut self, mem: &mut impl Memory, addr: u64, len: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) || len == 0 {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if self.in_loaded(addr, span) {
            return 0;
        }
        let Some(end) = addr.checked_add(span) else {
            return -errno::EINVAL;
        };
        if addr < self.lo || end > self.hi {
            return -errno::EINVAL;
        }
        if let Err(e) = self.remove(addr, end) {
            return -e;
        }
        self.release_unused(mem, addr, end);
        mem.unmap(addr, end - addr);
        0
    }

    /// `mremap` of a mapping in the window: a smaller one gives back its tail; a larger one grows
    /// where it is when the pages after it are free, or, with [`remap::MAYMOVE`], moves to a new
    /// place with its bytes, and the old range is no longer mapped. Gives the mapping's address.
    /// `MREMAP_FIXED` and `MREMAP_DONTUNMAP` are `ENOSYS`.
    pub fn mremap(
        &mut self,
        mem: &mut impl Memory,
        addr: u64,
        old_len: u64,
        new_len: u64,
        flags: u64,
    ) -> Result<u64, i64> {
        if flags & !(remap::MAYMOVE | remap::FIXED | remap::DONTUNMAP) != 0
            || !addr.is_multiple_of(PAGE)
            || new_len == 0
        {
            return Err(errno::EINVAL);
        }
        if flags & (remap::FIXED | remap::DONTUNMAP) != 0 {
            return Err(errno::ENOSYS);
        }
        let old_span = page_span(old_len).ok_or(errno::EINVAL)?;
        let new_span = page_span(new_len).ok_or(errno::ENOMEM)?;
        let old_end = addr.checked_add(old_span).ok_or(errno::EFAULT)?;
        // Linux takes an old length of 0 as a second mapping of shared memory, which no mapping
        // here is.
        if old_span == 0 {
            return Err(errno::EINVAL);
        }
        if addr < self.lo || old_end > self.hi || !self.covers(addr, old_span) {
            return Err(errno::EFAULT);
        }
        if new_span <= old_span {
            if new_span < old_span {
                self.remove(addr + new_span, old_end)?;
                self.release_unused(mem, addr + new_span, old_end);
                mem.unmap(addr + new_span, old_end - (addr + new_span));
            }
            return Ok(addr);
        }
        let orig_prot = self
            .prot_at(addr)
            .unwrap_or((prot::READ | prot::WRITE) as u8);
        if let Some(new_end) = addr.checked_add(new_span)
            && new_end <= self.hi
            && !self.in_use(old_end, new_end)
        {
            mem.zero(old_end, (new_end - old_end) as usize)
                .ok_or(errno::ENOMEM)?;
            self.insert(old_end, new_end, orig_prot)?;
            let _ = mem.protect(old_end, new_end - old_end, u64::from(orig_prot));
            return Ok(addr);
        }
        if flags & remap::MAYMOVE == 0 {
            return Err(errno::ENOMEM);
        }
        let at = self.find(new_span).ok_or(errno::ENOMEM)?;
        mem.zero(at, new_span as usize).ok_or(errno::ENOMEM)?;
        let mut page = [0u8; PAGE as usize];
        for off in (0..old_span).step_by(PAGE as usize) {
            page.copy_from_slice(mem.bytes(addr + off, PAGE as usize).ok_or(errno::EFAULT)?);
            mem.bytes_mut(at + off, PAGE as usize)
                .ok_or(errno::ENOMEM)?
                .copy_from_slice(&page);
        }
        self.remove(addr, old_end)?;
        if let Err(e) = self.insert(at, at + new_span, orig_prot) {
            // Putting back what was just taken out needs no span more than there was.
            let _ = self.insert(addr, old_end, orig_prot);
            return Err(e);
        }
        let _ = mem.protect(at, new_span, u64::from(orig_prot));
        self.release_unused(mem, addr, old_end);
        mem.unmap(addr, old_end - addr);
        Ok(at)
    }

    /// `mprotect`: updates tracked protections and enforces them through `Memory::protect`.
    pub fn mprotect(&mut self, mem: &mut impl Memory, addr: u64, len: u64, prot_bits: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) {
            return -errno::EINVAL;
        }
        let span = page_span(len).unwrap_or(u64::MAX);
        if !self.maps(addr, span) {
            return -errno::ENOMEM;
        }
        if prot_bits & !prot::ALL != 0 {
            return -errno::EINVAL;
        }
        if span == 0 {
            return 0;
        }
        let Some(end) = addr.checked_add(span) else {
            return -errno::ENOMEM;
        };
        if addr >= self.lo && end <= self.hi {
            let mut has_no_write = false;
            let mut all_no_write = true;
            for i in 0..self.count {
                let s = self.spans[i];
                if s.end() <= addr || s.start() >= end {
                    continue;
                }
                if self.prots[i] & NO_WRITE != 0 {
                    has_no_write = true;
                } else {
                    all_no_write = false;
                }
            }
            if has_no_write && prot_bits & prot::WRITE != 0 {
                return -errno::EACCES;
            }
            let keep_no_write = has_no_write && all_no_write;
            let target_prot =
                (prot_bits & prot::ALL) as u8 | if keep_no_write { NO_WRITE } else { 0 };
            if !self.can_reprotect(addr, end, target_prot) {
                return -errno::ENOMEM;
            }
            if mem.protect(addr, span, prot_bits).is_none() {
                return -errno::ENOMEM;
            }
            if let Err(e) = self.set_span_prot_flags(addr, span, prot_bits, keep_no_write) {
                return -e;
            }
        } else {
            if mem.protect(addr, span, prot_bits).is_none() {
                return -errno::ENOMEM;
            }
            self.add_region(addr, end, prot_bits);
        }
        0
    }

    /// `madvise`: `DONTNEED` and `FREE` leave the range mapped and reading as zero: its whole
    /// blocks go back to the memory, and the pages at its edges are zeroed.
    pub fn madvise(&mut self, mem: &mut impl Memory, addr: u64, len: u64, advice_nr: u64) -> i64 {
        if !addr.is_multiple_of(PAGE) {
            return -errno::EINVAL;
        }
        match advice_nr {
            advice::NORMAL => 0,
            advice::DONTNEED | advice::FREE => {
                let Some(span) = page_span(len) else {
                    return -errno::ENOMEM;
                };
                if span == 0 {
                    return 0;
                }
                if !self.covers(addr, span) {
                    return -errno::ENOMEM;
                }
                let end = addr + span;
                let first = addr.div_ceil(BLOCK) * BLOCK;
                let last = end / BLOCK * BLOCK;
                if first >= last {
                    return mem.zero(addr, span as usize).map_or(-errno::ENOMEM, |()| 0);
                }
                let edges = [(addr, first), (last, end)];
                for (a, b) in edges {
                    if a < b && mem.zero(a, (b - a) as usize).is_none() {
                        return -errno::ENOMEM;
                    }
                }
                mem.release(first, last - first);
                0
            }
            _ => -errno::EINVAL,
        }
    }
}
