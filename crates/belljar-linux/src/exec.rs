//! `execve` and `execveat`: the program that calls is replaced by the one its path
//! names, from the image or the layer, with its interpreter and, for a `#!` script, the script's
//! interpreter.
//!
//! Every check is made while the old program still runs, so a refusal is an errno it gets back,
//! as on Linux. The arguments, the environment, the files' first bytes and the new stack's image
//! are staged in the free block below the stack (`Heap::gap`), which no program uses. Then the
//! old address space goes back, the new program's segments are copied in, and the stack's image
//! is copied to the top of the stack.

use belljar_image::{Access, Kind, Last, layer::LayerView};

use crate::elf;
use crate::layer::{LayerZone, PathBuf, layer_errno};
use crate::{FDS, Memory, Sentry, Step, errno, flags};

/// The most times a `#!` script's interpreter may be a script in turn, as Linux allows.
const MAX_REWRITES: usize = 4;
/// The bytes of a script's first line that are read, as Linux reads them.
const SCRIPT_LINE: usize = 256;
/// The longest single argument or environment string, as Linux's `MAX_ARG_STRLEN`.
const MAX_STRING: usize = 128 << 10;
/// Where in the staging block the program's first bytes are read.
const HEAD_MAIN: usize = 0;
/// Where the interpreter's first bytes are read.
const HEAD_INTERP: usize = elf::HEAD;
/// Where the staged strings start: the path, a script's words, the arguments, the environment.
const STRINGS: usize = 64 << 10;
/// Where the new stack's image is built, to the block's end.
const IMAGE: usize = 1 << 20;
/// The staging block.
const STAGE: usize = 2 << 20;
/// The most words a chain of scripts puts before the arguments: three for each script.
const MAX_PREFIX: usize = 3 * MAX_REWRITES;
/// `AT_SYMLINK_NOFOLLOW` for `execveat`.
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
/// `O_CLOEXEC`, for `openat`.
pub(crate) const O_CLOEXEC: u64 = 0o2000000;

/// Where a program that `execve` loaded starts. The caller asks the host for `AT_RANDOM`'s 16
/// bytes at `random_at`, clears every register, and resumes the program at `entry` with its stack
/// pointer at `sp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecStart {
    /// The first instruction: the interpreter's entry, or the program's own.
    pub entry: u64,
    /// The stack pointer, where `argc` is.
    pub sp: u64,
    /// Where the 16 random bytes go.
    pub random_at: u64,
}

/// A file to run: its bytes in the image, or a file of the layer, `len` bytes long, named by a
/// path the caller keeps.
#[derive(Clone, Copy)]
enum Exe<'a> {
    Image(&'a [u8]),
    Layer(u64),
}

impl Exe<'_> {
    fn len(&self) -> u64 {
        match self {
            Exe::Image(data) => data.len() as u64,
            Exe::Layer(len) => *len,
        }
    }
}

/// Reads `out.len()` bytes or fewer of `exe` from `at`; gives the count read.
fn read_exe(
    image: &belljar_image::Image<'_>,
    layer: Option<&LayerZone<'_>>,
    exe: Exe<'_>,
    path: &[u8],
    at: u64,
    out: &mut [u8],
) -> Result<usize, i64> {
    match exe {
        Exe::Image(data) => {
            let start = usize::try_from(at).unwrap_or(usize::MAX).min(data.len());
            let n = (data.len() - start).min(out.len());
            out[..n].copy_from_slice(&data[start..start + n]);
            Ok(n)
        }
        Exe::Layer(_) => {
            let zone = layer.ok_or(errno::EIO)?;
            let view = LayerView::open(zone.mem, image).map_err(|_| errno::EIO)?;
            view.read_at(path, at, out).map_err(layer_errno)
        }
    }
}

/// The NUL-ended strings of a staged area, `left` of them.
#[derive(Clone)]
struct Strings<'s> {
    rest: &'s [u8],
    left: usize,
}

impl<'s> Iterator for Strings<'s> {
    type Item = &'s [u8];
    fn next(&mut self) -> Option<&'s [u8]> {
        if self.left == 0 {
            return None;
        }
        self.left -= 1;
        let end = self.rest.iter().position(|b| *b == 0)?;
        let s = &self.rest[..end];
        self.rest = &self.rest[end + 1..];
        Some(s)
    }
}

/// A staged string: its offset in the staging block and its length.
type Staged = (usize, usize);

/// The most times a `#!` script's interpreter may be a script in turn, for a platform that starts
/// a world's first program from its path as `execve` does.
pub const SCRIPT_REWRITES: usize = MAX_REWRITES;

/// A script's `#!` line, from the first bytes of a file: its interpreter and its one optional
/// argument, as Linux reads them (ADR hf8d). `None` when the file is not a script, or its line
/// names no interpreter.
pub fn script(head: &[u8]) -> Option<(&[u8], Option<&[u8]>)> {
    if !head.starts_with(b"#!") {
        return None;
    }
    let ((at, len), arg) = script_line(head)?;
    Some((&head[at..at + len], arg.map(|(a, l)| &head[a..a + l])))
}

/// A script's `#!` line, from `head`: the interpreter and its one optional argument, as offsets
/// into `head`. `None` when there is no interpreter.
fn script_line(head: &[u8]) -> Option<(Staged, Option<Staged>)> {
    let line = &head[..head.len().min(SCRIPT_LINE)];
    let end = line.iter().position(|b| *b == b'\n').unwrap_or(line.len());
    let blank = |b: &u8| *b == b' ' || *b == b'\t';
    let mut at = 2;
    while at < end && blank(&line[at]) {
        at += 1;
    }
    let start = at;
    while at < end && !blank(&line[at]) && line[at] != 0 {
        at += 1;
    }
    if at == start {
        return None;
    }
    let interp = (start, at - start);
    while at < end && blank(&line[at]) {
        at += 1;
    }
    let mut stop = line[at..end]
        .iter()
        .position(|b| *b == 0)
        .map_or(end, |p| at + p);
    while stop > at && blank(&line[stop - 1]) {
        stop -= 1;
    }
    let arg = (stop > at).then_some((at, stop - at));
    Some((interp, arg))
}

impl<'a, M: Memory> Sentry<'a, M> {
    /// `execve(path, argv, envp)` and `execveat(dirfd, path, argv, envp, flags)`.
    pub(crate) fn execve(
        &mut self,
        dirfd: u64,
        path: u64,
        argv: u64,
        envp: u64,
        at_flags: u64,
    ) -> Step {
        if at_flags & (flags::AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW) != 0 {
            return Step::Return(-errno::ENOSYS);
        }
        if at_flags != 0 {
            return Step::Return(-errno::EINVAL);
        }
        if self.process_threads() > 1 {
            return Step::Return(-errno::EAGAIN);
        }
        let Some(gap) = self.heap.gap() else {
            return Step::Return(-errno::ENOMEM);
        };
        let Some(stage) = self.mem.back_stage(gap) else {
            return Step::Return(-errno::ENOMEM);
        };
        let step = self.exec_staged(stage, dirfd, path, argv, envp);
        if !matches!(step, Step::Exec(_)) {
            // A refusal leaves the old program as it was, with the staging block given back.
            self.mem.release_stage(stage);
        }
        step
    }

    /// The checks, then the point of no return, with the staging block at `stage` backed.
    fn exec_staged(&mut self, stage: u64, dirfd: u64, path: u64, argv: u64, envp: u64) -> Step {
        let mut cur = STRINGS;
        let mut main_path = PathBuf::root();
        let mut interp_path = PathBuf::root();
        let mut name = [0; 16];
        let checked = (|| {
            let execfn = self.stage_string(path, stage, &mut cur)?;
            if execfn.1 == 0 {
                return Err(errno::ENOENT);
            }
            // A chain of scripts, each replaced by its interpreter, ends in an ELF file.
            let mut prefix = [(0usize, 0usize); MAX_PREFIX];
            let (mut words, mut skip, mut rewrites) = (0usize, 0usize, 0usize);
            let mut file = execfn;
            let mut from = dirfd;
            let mut vectors = None;
            let (main, main_elf) = loop {
                let exe = {
                    let raw = self.staged(stage, file)?;
                    self.find_exe(from, raw, &mut main_path)?
                };
                // As on Linux, the arguments are copied once the file is found, before its format
                // is read: a list too long is E2BIG whatever the file is.
                if vectors.is_none() {
                    let args = self.stage_vector(argv, stage, &mut cur)?;
                    vectors = Some((args, self.stage_vector(envp, stage, &mut cur)?));
                }
                let n = self.read_head(stage, HEAD_MAIN, exe, &main_path)?;
                let head = self.mem.bytes(stage, n).ok_or(errno::EFAULT)?;
                if !head.starts_with(b"#!") {
                    break (exe, elf::read(head, exe.len()).map_err(|_| errno::ENOEXEC)?);
                }
                rewrites += 1;
                if rewrites > MAX_REWRITES {
                    return Err(errno::ELOOP);
                }
                let (interp, arg) = script_line(head).ok_or(errno::ENOEXEC)?;
                let interp = self.stage_from_head(stage, interp, &mut cur)?;
                let arg = match arg {
                    Some(a) => Some(self.stage_from_head(stage, a, &mut cur)?),
                    None => None,
                };
                // Linux's order: the interpreter, its argument, the script's path, then what came
                // after the old first word.
                let mut next = [(0usize, 0usize); MAX_PREFIX];
                let mut n = 0;
                next[n] = interp;
                n += 1;
                if let Some(a) = arg {
                    next[n] = a;
                    n += 1;
                }
                next[n] = file;
                n += 1;
                if words == 0 {
                    skip = 1;
                } else {
                    for w in &prefix[1..words] {
                        next[n] = *w;
                        n += 1;
                    }
                }
                prefix = next;
                words = n;
                file = interp;
                from = flags::AT_FDCWD;
            };
            // The interpreter's path lies in the head, or anywhere else in the file: then it is
            // read into the interpreter's head, which its own head replaces once it is found.
            let raw = match main_elf.interpreter_at() {
                Some((offset, len)) if offset + len as u64 > elf::HEAD as u64 => {
                    let at = stage + HEAD_INTERP as u64;
                    let out = self.mem.bytes_mut(at, len).ok_or(errno::EFAULT)?;
                    let path = main_path.as_bytes();
                    if read_exe(&self.image, self.layer.as_ref(), main, path, offset, out)? != len {
                        return Err(errno::ENOEXEC);
                    }
                    let bytes = self.mem.bytes(at, len).ok_or(errno::EFAULT)?;
                    Some(elf::interpreter_path(bytes).map_err(|_| errno::ENOEXEC)?)
                }
                _ => main_elf.interpreter(self.mem.bytes(stage, elf::HEAD).ok_or(errno::EFAULT)?),
            };
            let interp = match raw {
                Some(raw) => {
                    let exe = self
                        .find_exe(flags::AT_FDCWD, raw, &mut interp_path)
                        .map_err(|e| if e == errno::EACCES { e } else { errno::ENOENT })?;
                    let n = self.read_head(stage, HEAD_INTERP, exe, &interp_path)?;
                    let head = self
                        .mem
                        .bytes(stage + HEAD_INTERP as u64, n)
                        .ok_or(errno::EFAULT)?;
                    Some((exe, elf::read(head, exe.len()).map_err(|_| errno::ENOEXEC)?))
                }
                None => None,
            };
            let range = elf::range_for(&main_elf, &self.heap.program_ranges())
                .map_err(|_| errno::ENOEXEC)?;
            let placed = elf::place(&main_elf, interp.as_ref().map(|(_, e)| e), range)
                .map_err(|_| errno::ENOEXEC)?;
            let base = placed
                .end
                .checked_next_multiple_of(crate::heap::BLOCK)
                .ok_or(errno::ENOEXEC)?;
            let heap = self.heap.restart_in(base, range).ok_or(errno::ENOEXEC)?;
            let (args, env) = vectors.ok_or(errno::EFAULT)?;
            // The new stack's image, built where it will not be released.
            let top = self.heap.stack_end() - 64;
            let block = self.mem.bytes_mut(stage, STAGE).ok_or(errno::EFAULT)?;
            let (strings, image) = block.split_at_mut(IMAGE);
            let strings = &*strings;
            let all_args = prefix[..words]
                .iter()
                .map(|&(o, l)| &strings[o..o + l])
                .chain(
                    Strings {
                        rest: &strings[args.0..],
                        left: args.1,
                    }
                    .skip(skip),
                );
            let all_env = Strings {
                rest: &strings[env.0..],
                left: env.1,
            };
            let execfn = &strings[execfn.0..execfn.0 + execfn.1];
            // Keep the requested basename even for a symlink to a multicall binary.
            name = crate::procfs::comm(execfn);
            let need = elf::stack_len(all_args.clone(), all_env.clone(), execfn);
            if need > image.len() {
                return Err(errno::E2BIG);
            }
            let stack = elf::write_stack(
                &mut image[..need],
                top,
                all_args,
                all_env,
                execfn,
                &elf::Aux {
                    hwcap: self.caps.hwcap,
                    hwcap2: self.caps.hwcap2,
                    ..placed.aux
                },
                [0; 16],
            )
            .map_err(|_| errno::E2BIG)?;
            let image_len = (top - stack.sp) as usize;
            // A process that shares its parent's space gets its own, the last check.
            let space = self.exec_space()?;
            Ok((
                main,
                main_elf,
                interp,
                placed,
                heap,
                stack,
                need - image_len,
                image_len,
                space,
            ))
        })();
        let (main, main_elf, interp, placed, heap, stack, image_at, image_len, space) =
            match checked {
                Ok(c) => c,
                Err(e) => return Step::Return(-e),
            };

        // The point of no return: the old program goes, or, in a space another process runs, the
        // process moves to a new one and leaves the old as it was.
        match space {
            Some(new) => self.move_to_space(new, heap),
            None => {
                self.forget_shared_space();
                self.heap.release_all(&mut self.mem);
                self.heap = heap;
            }
        }
        self.close_on_exec();
        self.threads.exec();
        self.signals_exec();
        self.exe = crate::selfinfo::ExePath::of(main_path.as_bytes());
        // Its parent may no longer move it to another group.
        let cur = self.procs.cur;
        self.procs.procs[cur].comm = name;
        self.procs.procs[cur].execed = true;
        // A parent waiting since `vfork` goes on.
        self.release_vfork(self.procs.cur);
        let loaded = (|| {
            for seg in main_elf.segments() {
                self.load_segment(main, main_path.as_bytes(), seg, placed.bias)?;
            }
            if let Some((exe, ielf)) = &interp {
                for seg in ielf.segments() {
                    self.load_segment(*exe, interp_path.as_bytes(), seg, placed.interp_bias)?;
                }
            }
            // Apply ELF segment protections after all segment bytes are copied in.
            for seg in main_elf.segments() {
                self.protect_segment(seg, placed.bias)?;
            }
            if let Some((_, ielf)) = &interp {
                for seg in ielf.segments() {
                    self.protect_segment(seg, placed.interp_bias)?;
                }
            }
            self.copy_stack(stage + (IMAGE + image_at) as u64, stack.sp, image_len)
        })();
        self.mem.release_stage(stage);
        match loaded {
            Some(()) => Step::Exec(ExecStart {
                entry: placed.entry,
                sp: stack.sp,
                random_at: stack.random_at,
            }),
            None => Step::ExecFailed,
        }
    }

    /// Finds the file `raw` names from `dirfd`, through the layer when it has changes, and checks
    /// that it may be run: a regular file with an execute bit.
    fn find_exe(&self, dirfd: u64, raw: &[u8], out: &mut PathBuf) -> Result<Exe<'a>, i64> {
        if raw.is_empty() {
            return Err(errno::ENOENT);
        }
        if self.layer.is_none() || self.changes == 0 {
            let from = self.base_for(dirfd, raw)?;
            let entry = self.lookup(from, raw, Last::Follow)?;
            if entry.kind() != Kind::File || entry.mode() & 0o111 == 0 {
                return Err(errno::EACCES);
            }
            self.reads.record(Access::Open, entry.number());
            // The path is kept for `/proc/self/exe`.
            crate::layer::image_path(&self.image, entry.number(), out)?;
            return Ok(Exe::Image(
                self.image.content(&entry).map_err(|_| errno::EIO)?,
            ));
        }
        let found = self.lookup_raw_in_layer(dirfd, raw, true, out)?;
        let stat = found.stat.ok_or(errno::ENOENT)?;
        if stat.kind != Kind::File || stat.mode & 0o111 == 0 {
            return Err(errno::EACCES);
        }
        self.record(Access::Open, &stat);
        Ok(Exe::Layer(stat.size))
    }

    /// Reads the first bytes of `exe` into the staging block at `at`; gives how many.
    fn read_head(
        &mut self,
        stage: u64,
        at: usize,
        exe: Exe<'a>,
        path: &PathBuf,
    ) -> Result<usize, i64> {
        let out = self
            .mem
            .bytes_mut(stage + at as u64, elf::HEAD)
            .ok_or(errno::EFAULT)?;
        read_exe(
            &self.image,
            self.layer.as_ref(),
            exe,
            path.as_bytes(),
            0,
            out,
        )
    }

    /// The staged string `s`, borrowed from the staging block.
    fn staged(&self, stage: u64, s: Staged) -> Result<&[u8], i64> {
        self.mem.bytes(stage + s.0 as u64, s.1).ok_or(errno::EFAULT)
    }

    /// Copies the program's NUL-ended string at `src` to the staging block at `cur`, and moves
    /// `cur` past it and its NUL. `E2BIG` when the strings outgrow their area or one is longer
    /// than Linux takes.
    fn stage_string(&mut self, src: u64, stage: u64, cur: &mut usize) -> Result<Staged, i64> {
        let start = *cur;
        let mut chunk = [0u8; 256];
        loop {
            let at = src
                .checked_add((*cur - start) as u64)
                .ok_or(errno::EFAULT)?;
            // A chunk where the memory allows it, else a byte: a string may end at a boundary.
            let n = if self.mem.bytes(at, chunk.len()).is_some() {
                chunk.len()
            } else {
                1
            };
            let bytes = self.mem.bytes(at, n).ok_or(errno::EFAULT)?;
            let nul = bytes.iter().position(|b| *b == 0);
            let take = nul.map_or(n, |p| p + 1);
            chunk[..take].copy_from_slice(&bytes[..take]);
            if *cur + take > IMAGE || *cur + take - start > MAX_STRING + 1 {
                return Err(errno::E2BIG);
            }
            self.mem
                .bytes_mut(stage + *cur as u64, take)
                .ok_or(errno::EFAULT)?
                .copy_from_slice(&chunk[..take]);
            *cur += take;
            if nul.is_some() {
                return Ok((start, *cur - start - 1));
            }
        }
    }

    /// Copies the bytes `s` of the head at the staging block's start to the strings at `cur`,
    /// with a NUL.
    fn stage_from_head(&mut self, stage: u64, s: Staged, cur: &mut usize) -> Result<Staged, i64> {
        if *cur + s.1 + 1 > IMAGE {
            return Err(errno::E2BIG);
        }
        let block = self.mem.bytes_mut(stage, STAGE).ok_or(errno::EFAULT)?;
        let at = HEAD_MAIN + s.0;
        block.copy_within(at..at + s.1, *cur);
        block[*cur + s.1] = 0;
        let staged = (*cur, s.1);
        *cur += s.1 + 1;
        Ok(staged)
    }

    /// Stages the program's NULL-ended vector of strings at `addr` (none when `addr` is 0): gives
    /// where the first is and how many there are.
    fn stage_vector(&mut self, addr: u64, stage: u64, cur: &mut usize) -> Result<Staged, i64> {
        let start = *cur;
        let mut count = 0usize;
        if addr == 0 {
            return Ok((start, 0));
        }
        loop {
            let at = addr.checked_add(count as u64 * 8).ok_or(errno::EFAULT)?;
            let word = self.mem.bytes(at, 8).ok_or(errno::EFAULT)?;
            let ptr = u64::from_le_bytes(word.try_into().map_err(|_| errno::EFAULT)?);
            if ptr == 0 {
                return Ok((start, count));
            }
            self.stage_string(ptr, stage, cur)?;
            count += 1;
        }
    }

    /// Copies one segment's bytes from its file to the new program's memory. The rest of the
    /// segment is zero, as the memory is new.
    fn load_segment(
        &mut self,
        exe: Exe<'a>,
        path: &[u8],
        seg: &elf::Segment,
        bias: u64,
    ) -> Option<()> {
        if seg.filesz == 0 {
            return Some(());
        }
        let len = usize::try_from(seg.filesz).ok()?;
        let out = self.mem.bytes_mut(seg.vaddr + bias, len)?;
        let n = read_exe(&self.image, self.layer.as_ref(), exe, path, seg.offset, out).ok()?;
        self.mem.sync_code(seg.vaddr + bias, len);
        (n == len).then_some(())
    }

    /// Records and enforces the hardware page protections of one loaded ELF segment.
    fn protect_segment(&mut self, seg: &elf::Segment, bias: u64) -> Option<()> {
        if seg.memsz == 0 {
            return Some(());
        }
        let raw_start = seg.vaddr.checked_add(bias)?;
        let raw_end = raw_start.checked_add(seg.memsz)?;
        let start = raw_start / crate::heap::PAGE * crate::heap::PAGE;
        let end = raw_end.div_ceil(crate::heap::PAGE) * crate::heap::PAGE;
        let prot = seg.prot();
        self.heap.add_region(start, end, prot);
        self.mem.protect(start, end - start, prot)
    }

    /// Copies `len` bytes of the stack's image from `from` in the staging block to `to`.
    fn copy_stack(&mut self, from: u64, to: u64, len: usize) -> Option<()> {
        let mut chunk = [0u8; 1024];
        let mut done = 0;
        while done < len {
            let n = (len - done).min(chunk.len());
            chunk[..n].copy_from_slice(self.mem.bytes(from + done as u64, n)?);
            self.mem
                .bytes_mut(to + done as u64, n)?
                .copy_from_slice(&chunk[..n]);
            done += n;
        }
        Some(())
    }

    /// Marks `fd` of the running process close-on-exec, or not.
    pub(crate) fn mark_cloexec(&mut self, fd: i64, on: bool) {
        self.mark_cloexec_of(self.procs.cur, fd, on);
    }

    /// Marks `fd` of process `p` close-on-exec, or not; the marks are in its record.
    pub(crate) fn mark_cloexec_of(&mut self, p: usize, fd: i64, on: bool) {
        if let Ok(fd) = usize::try_from(fd)
            && fd < FDS
        {
            let marks = &mut self.procs.procs[p].cloexec;
            if on {
                marks[fd / 64] |= 1 << (fd % 64);
            } else {
                marks[fd / 64] &= !(1 << (fd % 64));
            }
        }
    }

    /// Whether `fd` is marked close-on-exec.
    pub(crate) fn is_cloexec(&self, fd: u64) -> bool {
        fd < FDS as u64
            && self.procs.procs[self.procs.cur].cloexec[fd as usize / 64] & (1 << (fd % 64)) != 0
    }
}
