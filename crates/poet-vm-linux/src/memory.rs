//! Guest memory port ([`Memory`]) and slice-backed test memory ([`SliceMemory`]).

use crate::{
    Heap, INOTIFY_AREA, MAX_PROCS, PIPE_SIZE, PIPES, PIPES_PER_BLOCK, Release, WAIT_WORDS, heap,
};

/// The guest's memory as the sentry sees it. An implementation gives `None` for a range that is
/// not mapped, and refuses a write into the image.
pub trait Memory {
    /// Prefer whole-block alignment for large private mappings when space allows.
    fn align_large_mappings(&self) -> bool {
        false
    }

    /// The bytes at `addr`, `len` long, if they are readable.
    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]>;
    /// The bytes at `addr`, `len` long, if they are writable.
    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]>;
    /// Zeroes the bytes at `addr`, `len` long, if they are writable. An implementation may use a
    /// faster way than writing each byte; the default writes them.
    fn zero(&mut self, addr: u64, len: usize) -> Option<()> {
        self.bytes_mut(addr, len)?.fill(0);
        Some(())
    }
    /// The guest address of `bytes`, when they are bytes of the image: a mapping of an image
    /// file points there. The default knows no image, so every mapping is a copy.
    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        let _ = bytes;
        None
    }
    /// The image's guest range, start and end, if the memory has one.
    fn image_span(&self) -> Option<(u64, u64)> {
        None
    }
    /// Asks the host a link call ([`crate::link::op`]) with its arguments, and gives its answer: a
    /// value, or a negative errno. The default has no host, so every call is `ENOSYS`.
    fn host_link(&self, op: u64, args: [u64; 5]) -> i64 {
        let _ = (op, args);
        -38
    }
    /// Whether the world has a boundary port of its caller's, so a `socket` makes a link. The
    /// default has none.
    fn boundary_open(&self) -> bool {
        false
    }
    /// Names the image's pages from `image_addr`, `len` bytes of whole pages, at the program's
    /// `addr`, which the heap has just handed out zeroed: the program reads the image's bytes
    /// there, and its first write to a page copies that page. `None` when the memory
    /// cannot name them, and nothing is changed: the caller copies the bytes. The default names
    /// none.
    fn map_image(&mut self, addr: u64, image_addr: u64, len: u64) -> Option<()> {
        let _ = (addr, image_addr, len);
        None
    }
    /// The whole 2 MiB blocks at `[addr, addr + len)` are not needed: nothing maps them, or the
    /// program said so with `madvise`. They read as zero when next touched, and the memory may
    /// take back what backs them. The default zeroes them.
    fn release(&mut self, addr: u64, len: u64) {
        let _ = self.zero(addr, len as usize);
    }
    /// Applies Linux `PROT_*` bits (`prot_bits`) to the page-aligned range `[addr, addr + len)`
    /// in hardware page tables. Returns `None` if page table allocation fails. The default does
    /// nothing.
    fn protect(&mut self, addr: u64, len: u64, prot_bits: u64) -> Option<()> {
        let _ = (addr, len, prot_bits);
        Some(())
    }
    /// Invalidates page-table entries for `[addr, addr + len)` after `munmap` or `mremap` when
    /// surrounding pages keep the containing 2 MiB block alive. The default does nothing.
    fn unmap(&mut self, addr: u64, len: u64) {
        let _ = (addr, len);
    }
    /// The sentry wrote code at `[addr, addr + len)` with data stores, such as an `execve`'s
    /// segments: the instruction cache must not run what was there before. The default,
    /// for memory no processor runs, does nothing.
    fn sync_code(&mut self, addr: u64, len: usize) {
        let _ = (addr, len);
    }
    /// The memory the program may use, and how much of it is free, in bytes, for `sysinfo`. The
    /// default knows none.
    fn measure_ram(&self) -> Option<Ram> {
        None
    }
    /// The next block of memory to give back to the host at counter `now`, if one is due.
    /// The default holds no blocks.
    fn release_due(&mut self, now: u64) -> Option<Release> {
        let _ = now;
        None
    }
    /// Backs the buffer of pipe `pipe`, below [`PIPES`], of [`PIPE_SIZE`] bytes in memory the
    /// program cannot reach, with the others of its 2 MiB block
    /// ([`PIPES_PER_BLOCK`]); a buffer backed before stays so. `false` when the memory
    /// has none to give, and `pipe2` is `ENOMEM`. The default has none.
    fn back_pipe(&mut self, pipe: usize) -> bool {
        let _ = pipe;
        false
    }
    /// Copies `len` bytes between the program's memory at `addr` and the buffer of pipe `pipe`
    /// at `at`, into the pipe when `into_pipe`, out of it otherwise; `at + len` is at most
    /// [`PIPE_SIZE`]. `None` when the program's range is not its memory.
    fn pipe_copy(
        &mut self,
        pipe: usize,
        at: usize,
        addr: u64,
        len: usize,
        into_pipe: bool,
    ) -> Option<()> {
        let _ = (pipe, at, addr, len, into_pipe);
        None
    }
    /// Sets wait word `word`, below [`WAIT_WORDS`], to `value`: a pipe's change counter,
    /// then a process's, in a word the host reads for a wait and the
    /// program cannot write. Gives the word's address.
    fn set_wait_word(&mut self, word: usize, value: u32) -> u64 {
        let _ = (word, value);
        0
    }
    /// Backs the block `execve` stages its arguments in, [`heap::BLOCK`] bytes, and gives its
    /// address, which every address space reaches. The default stages in `gap`, a free
    /// block of the running space.
    fn back_stage(&mut self, gap: u64) -> Option<u64> {
        self.bytes_mut(gap, heap::BLOCK as usize)?;
        Some(gap)
    }
    /// Gives back the staging block at `at`.
    fn release_stage(&mut self, at: u64) {
        self.release(at, heap::BLOCK);
    }
    /// Address of a read-only, EL0-executable `rt_sigreturn` trampoline (`mov x8, #139; svc #0`),
    /// when the platform provides one outside the guest's NX stack. `None` falls back to placing
    /// the trampoline on the signal frame (used by unit-test memory rigs).
    fn sigreturn_trampoline(&self) -> Option<u64> {
        None
    }
    /// Makes an address space for a process, with the mappings every space shares,
    /// and gives the memory's name for it; `None` when no table or name is left. The default has
    /// one space only.
    fn new_space(&mut self) -> Option<u32> {
        None
    }
    /// The records of the program's memory in each address space, [`MAX_PROCS`] of them or more,
    /// one for each space the sentry does not run at the moment. Asked for
    /// when a process first needs a space of its own, and each time the sentry moves between
    /// spaces, so an implementation may make room for them at the first ask. `None`: a world has
    /// one address space, and a `fork`, or an `execve` that needs a new space, is `ENOMEM`. The
    /// default has none.
    fn space_records(&mut self) -> Option<&mut [Heap]> {
        None
    }
    /// The bytes of inotify's watches and queues, [`INOTIFY_AREA`] of them, in memory the program
    /// cannot reach. Asked for at each inotify call, so an implementation may make
    /// room for them at the first ask; every byte pattern is valid and the first ask finds
    /// zeroes. `None`: `inotify_init1` is `ENOMEM`. The default has none.
    fn watch_area(&mut self) -> Option<&mut [u8]> {
        None
    }
    /// Makes an address space for a `fork`: a copy of the one the calling processor
    /// runs, as it is now, sharing every block with it until either writes one, and gives the
    /// memory's name for it. `None` when no table or name is left, and nothing changed. The
    /// default has one space only.
    fn fork_space(&mut self) -> Option<u32> {
        None
    }
    /// Accept a child-only ID write in a newly forked space. A platform returning
    /// true must finish it before starting the child, or discard it on startup
    /// failure. The default writes synchronously via `bytes_mut`.
    fn defer_child_tid(&mut self, _addr: u64, _tid: u32) -> bool {
        false
    }

    /// The calling processor runs space `id` from now on.
    fn enter_space(&mut self, id: u32) {
        let _ = id;
    }
    /// Gives back the tables of space `id`, which no processor runs and whose blocks were
    /// released.
    fn drop_space(&mut self, id: u32) {
        let _ = id;
    }
}

/// The memory a world may use, as `sysinfo` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ram {
    /// Every byte the program's memory may take.
    pub total: u64,
    /// The bytes not in use.
    pub free: u64,
}

/// A guest memory over two byte slices: the program's memory, writable, and the image,
/// read-only, each at its own guest address. For hosts and tests; the guest has its own,
/// over the addresses it maps.
pub struct SliceMemory<'m> {
    program_base: u64,
    program: &'m mut [u8],
    image_base: u64,
    image: &'m [u8],
    /// The pipes' buffers, when the test gives them.
    pipes: Option<&'m mut [u8]>,
    /// The pipes' change counters.
    words: [u32; WAIT_WORDS],
    /// The address spaces made, as names: every one is this memory, so a test sees which space a
    /// process runs, not what it holds. Bit `id` is set while space `id` exists.
    spaces: u128,
    /// The space the last `enter_space` named.
    entered: u32,
    /// How many spaces `fork_space` made.
    forked: u32,
    /// How many times `enter_space` was called.
    entries: u32,
    /// The pipes' 2 MiB blocks backed, a bit each.
    pipe_blocks: u32,
    /// The records of the address spaces, when the test gives them.
    records: Option<&'m mut [Heap]>,
    /// How many times the sentry asked for them.
    records_asked: u32,
    /// inotify's watches and queues, when the test gives them.
    watches: Option<&'m mut [u8]>,
    /// How many times `map_image` named the image's pages.
    image_maps: u32,
}

/// Where a [`SliceMemory`] says the wait words are: the address the guest keeps them at.
pub const SLICE_WAIT_WORDS: u64 = 0x4010_6000;

impl<'m> SliceMemory<'m> {
    /// `program` at guest address `program_base`, and `image` at `image_base`.
    pub fn new(
        program_base: u64,
        program: &'m mut [u8],
        image_base: u64,
        image: &'m [u8],
    ) -> SliceMemory<'m> {
        SliceMemory {
            program_base,
            program,
            image_base,
            image,
            pipes: None,
            words: [0; WAIT_WORDS],
            spaces: 1,
            entered: 0,
            forked: 0,
            entries: 0,
            pipe_blocks: 0,
            records: None,
            records_asked: 0,
            watches: None,
            image_maps: 0,
        }
    }

    /// How many times a file mapping named the image's pages rather than copying them.
    pub fn image_maps(&self) -> u32 {
        self.image_maps
    }

    /// How many address spaces `fork_space` made.
    pub fn forked(&self) -> u32 {
        self.forked
    }

    /// How many times a processor was told to run another space.
    pub fn entries(&self) -> u32 {
        self.entries
    }

    /// How many times the sentry asked for the records of the address spaces.
    pub fn records_asked(&self) -> u32 {
        self.records_asked
    }

    /// The address spaces that exist, a bit each by name: space 0 is the first.
    pub fn spaces(&self) -> u128 {
        self.spaces
    }

    /// The space the last `execve` that needed one moved to.
    pub fn entered(&self) -> u32 {
        self.entered
    }

    /// The same memory with `buffers`, at least [`PIPES`] × [`PIPE_SIZE`] bytes, for the pipes'
    /// bytes. Without them `pipe2` is `ENOMEM`.
    pub fn with_pipes(mut self, buffers: &'m mut [u8]) -> SliceMemory<'m> {
        self.pipes = (buffers.len() >= PIPES * PIPE_SIZE).then_some(buffers);
        self
    }

    /// With the records of the address spaces, [`MAX_PROCS`] of them or more: without them a
    /// world has one space.
    pub fn with_records(mut self, records: &'m mut [Heap]) -> SliceMemory<'m> {
        self.records = Some(records);
        self
    }

    /// Gives inotify's watches and queues, [`INOTIFY_AREA`] zeroed bytes or more.
    pub fn with_watch_area(mut self, area: &'m mut [u8]) -> SliceMemory<'m> {
        self.watches = Some(area);
        self
    }

    /// The pipes' 2 MiB blocks backed, a bit each, block `n` holding the buffers of pipes
    /// `n * PIPES_PER_BLOCK` on.
    pub fn pipe_blocks(&self) -> u32 {
        self.pipe_blocks
    }

    /// Wait word `word`: pipe `word`'s change counter, or process `word - PIPES`'s.
    pub fn wait_word(&self, word: usize) -> u32 {
        self.words[word]
    }

    /// The program's memory, as the run leaves it.
    pub fn program(&self) -> &[u8] {
        self.program
    }
}

/// The bytes at guest address `addr`, `len` long, if they lie in a slice that starts at `base`.
fn window(bytes: &[u8], base: u64, addr: u64, len: usize) -> Option<&[u8]> {
    let at = addr.checked_sub(base)? as usize;
    bytes.get(at..at.checked_add(len)?)
}

impl Memory for SliceMemory<'_> {
    fn bytes(&self, addr: u64, len: usize) -> Option<&[u8]> {
        window(self.program, self.program_base, addr, len)
            .or_else(|| window(self.image, self.image_base, addr, len))
    }

    fn bytes_mut(&mut self, addr: u64, len: usize) -> Option<&mut [u8]> {
        let at = addr.checked_sub(self.program_base)? as usize;
        self.program.get_mut(at..at.checked_add(len)?)
    }

    fn image_address(&self, bytes: &[u8]) -> Option<u64> {
        let at = (bytes.as_ptr() as usize).checked_sub(self.image.as_ptr() as usize)?;
        (at + bytes.len() <= self.image.len()).then_some(self.image_base + at as u64)
    }

    fn image_span(&self) -> Option<(u64, u64)> {
        Some((self.image_base, self.image_base + self.image.len() as u64))
    }

    /// A slice cannot name pages, so the image's bytes are copied into the program's slice; the
    /// count says the sentry asked.
    fn map_image(&mut self, addr: u64, image_addr: u64, len: u64) -> Option<()> {
        let from = image_addr.checked_sub(self.image_base)? as usize;
        let bytes = self.image.get(from..from.checked_add(len as usize)?)?;
        let at = addr.checked_sub(self.program_base)? as usize;
        self.program
            .get_mut(at..at.checked_add(len as usize)?)?
            .copy_from_slice(bytes);
        self.image_maps += 1;
        Some(())
    }

    /// The program's slice, all of it free: a slice keeps no count of its use.
    fn measure_ram(&self) -> Option<Ram> {
        let total = self.program.len() as u64;
        Some(Ram { total, free: total })
    }

    fn back_pipe(&mut self, pipe: usize) -> bool {
        if self.pipes.is_none() || pipe >= PIPES {
            return false;
        }
        self.pipe_blocks |= 1 << (pipe / PIPES_PER_BLOCK);
        true
    }

    fn pipe_copy(
        &mut self,
        pipe: usize,
        at: usize,
        addr: u64,
        len: usize,
        into_pipe: bool,
    ) -> Option<()> {
        let start = addr.checked_sub(self.program_base)? as usize;
        let program = self.program.get_mut(start..start.checked_add(len)?)?;
        let from = pipe.checked_mul(PIPE_SIZE)?.checked_add(at)?;
        if at + len > PIPE_SIZE || pipe >= PIPES {
            return None;
        }
        let buffer = self.pipes.as_deref_mut()?.get_mut(from..from + len)?;
        if into_pipe {
            buffer.copy_from_slice(program);
        } else {
            program.copy_from_slice(buffer);
        }
        Some(())
    }

    fn set_wait_word(&mut self, word: usize, value: u32) -> u64 {
        self.words[word] = value;
        SLICE_WAIT_WORDS + 4 * word as u64
    }

    fn new_space(&mut self) -> Option<u32> {
        let id = (!self.spaces).trailing_zeros();
        if id as usize > MAX_PROCS {
            return None;
        }
        self.spaces |= 1 << id;
        Some(id)
    }

    fn space_records(&mut self) -> Option<&mut [Heap]> {
        self.records_asked += 1;
        self.records.as_deref_mut()
    }

    fn watch_area(&mut self) -> Option<&mut [u8]> {
        self.watches
            .as_deref_mut()
            .filter(|a| a.len() >= INOTIFY_AREA)
            .map(|a| &mut a[..INOTIFY_AREA])
    }

    fn fork_space(&mut self) -> Option<u32> {
        let id = self.new_space()?;
        self.forked += 1;
        Some(id)
    }

    fn enter_space(&mut self, id: u32) {
        self.entered = id;
        self.entries += 1;
    }

    fn drop_space(&mut self, id: u32) {
        self.spaces &= !(1 << id);
    }
}
