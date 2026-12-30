//! A program's ELF file: its headers read and checked, the program and its interpreter placed in
//! the program's memory, and the stack a program starts with. The host loads
//! the first program with it, and the sentry every program `execve` names, so both follow one set
//! of rules. It allocates nothing: each caller copies the bytes into its own memory.
//!
//! A static executable (`ET_EXEC`) is placed where it says; a position-independent one (`ET_DYN`)
//! at the start of the program's memory; an interpreter its `PT_INTERP` names at the next 2 MiB
//! boundary after the program.

const EI_CLASS: usize = 4;
const EI_DATA: usize = 5;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const EM_AARCH64: u16 = 183;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_PHDR: u32 = 6;
/// ELF `p_flags`: execute.
pub const PF_X: u32 = 1;
/// ELF `p_flags`: write.
pub const PF_W: u32 = 2;
/// ELF `p_flags`: read.
pub const PF_R: u32 = 4;
/// The longest interpreter path: Linux's own limit is the page.
const INTERP_MAX: u64 = 4096;
/// The interpreter's place after the program: the next 2 MiB boundary.
const INTERP_ALIGN: u64 = 2 << 20;
/// The page Linux maps segments in, and `AT_PAGESZ`.
pub const PAGE: u64 = 4096;
/// The most loadable segments a file may have. A program or a C library's loader has two to four.
pub const MAX_SEGMENTS: usize = 16;
/// The bytes of a file read before its headers are checked: the ELF header and its program
/// headers must lie in them. The interpreter's path may lie anywhere in the file, as on Linux:
/// past these bytes, the caller reads it at [`Elf::interpreter_at`].
pub const HEAD: usize = 4096;

const AT_NULL: u64 = 0;
const AT_PHDR: u64 = 3;
const AT_PHENT: u64 = 4;
const AT_PHNUM: u64 = 5;
const AT_PAGESZ: u64 = 6;
const AT_BASE: u64 = 7;
const AT_FLAGS: u64 = 8;
const AT_ENTRY: u64 = 9;
const AT_UID: u64 = 11;
const AT_EUID: u64 = 12;
const AT_GID: u64 = 13;
const AT_EGID: u64 = 14;
const AT_PLATFORM: u64 = 15;
const AT_HWCAP: u64 = 16;
const AT_CLKTCK: u64 = 17;
const AT_SECURE: u64 = 23;
const AT_RANDOM: u64 = 25;
const AT_HWCAP2: u64 = 26;
const AT_EXECFN: u64 = 31;
/// The pairs of the auxiliary vector, `AT_NULL` among them.
const AUX_PAIRS: usize = 19;

/// Why a file is not a program belljar loads. Each is a constant: the host reports
/// [`ElfError::reason`], and the sentry answers `ENOEXEC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    /// It does not start with the ELF magic.
    NotElf,
    /// Not a 64-bit little-endian file.
    NotLittle64,
    /// Neither `ET_EXEC` nor `ET_DYN`.
    NotExecutable,
    /// Not for aarch64.
    NotAarch64,
    /// The header is cut short.
    TruncatedHeader,
    /// Program headers smaller than 56 bytes.
    HeadersTooSmall,
    /// The program headers do not lie in the bytes read.
    HeadersOutOfRange,
    /// A segment's bytes lie past the file's end, or it has more in the file than in memory.
    SegmentOutOfFile,
    /// The interpreter's path is empty, longer than [`INTERP_MAX`] or holds a NUL.
    BadInterpreterPath,
    /// No loadable segment.
    NoLoadableSegment,
    /// More than [`MAX_SEGMENTS`] loadable segments.
    TooManySegments,
    /// The entry is in no loadable segment.
    EntryOutside,
    /// The interpreter is fixed in place, or names an interpreter of its own.
    InterpreterNotMovable,
    /// A segment, once placed, falls outside the program's memory.
    SegmentOutside,
    /// The arguments, the environment and the auxiliary vector do not fit the stack's room.
    StackTooBig,
}

impl ElfError {
    /// What is wrong, for a person.
    pub fn reason(self) -> &'static str {
        match self {
            ElfError::NotElf => "not an ELF file",
            ElfError::NotLittle64 => "not a 64-bit little-endian file",
            ElfError::NotExecutable => "not an executable (ET_EXEC or ET_DYN)",
            ElfError::NotAarch64 => "not an aarch64 program",
            ElfError::TruncatedHeader => "truncated header",
            ElfError::HeadersTooSmall => "program headers too small",
            ElfError::HeadersOutOfRange => "program headers out of range",
            ElfError::SegmentOutOfFile => "segment out of file",
            ElfError::BadInterpreterPath => "the interpreter's path is empty, too long or damaged",
            ElfError::NoLoadableSegment => "no loadable segment",
            ElfError::TooManySegments => "too many loadable segments",
            ElfError::EntryOutside => "the entry is not in a loaded segment",
            ElfError::InterpreterNotMovable => {
                "the interpreter is not a position-independent static object"
            }
            ElfError::SegmentOutside => "a segment does not fit in the program's memory",
            ElfError::StackTooBig => "the arguments do not fit the stack",
        }
    }
}

/// One loadable segment: where it goes before placing, and where its bytes are in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Segment {
    /// Its address before placing.
    pub vaddr: u64,
    /// Its offset in the file.
    pub offset: u64,
    /// Its bytes in the file.
    pub filesz: u64,
    /// Its size in memory, at least `filesz`; the rest is zero.
    pub memsz: u64,
    /// Its ELF `p_flags` (`PF_R`, `PF_W`, `PF_X`).
    pub flags: u32,
}

impl Segment {
    /// Linux `PROT_*` bits corresponding to `self.flags`.
    pub fn prot(&self) -> u64 {
        use crate::heap::prot;
        let mut bits = 0u64;
        if self.flags & PF_R != 0 {
            bits |= prot::READ;
        }
        if self.flags & PF_W != 0 {
            bits |= prot::WRITE;
        }
        if self.flags & PF_X != 0 {
            bits |= prot::EXEC;
        }
        bits
    }
}

/// An ELF file's header and loadable segments, checked and not yet placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elf {
    /// Position-independent (`ET_DYN`): placed by the loader.
    pub movable: bool,
    entry: u64,
    phoff: u64,
    phnum: u64,
    phdr: Option<u64>,
    /// The interpreter's path, as its offset and length (with its NUL) in the file.
    interp: Option<(u64, usize)>,
    segments: [Segment; MAX_SEGMENTS],
    count: usize,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// Reads an aarch64 Linux ELF's header and program headers from `head`, the file's first bytes
/// (all of it, or at least [`HEAD`]), of a file `file_len` bytes long. The file is untrusted:
/// every offset is checked, and nothing panics.
pub fn read(head: &[u8], file_len: u64) -> Result<Elf, ElfError> {
    if head.get(0..4) != Some(b"\x7fELF") {
        return Err(ElfError::NotElf);
    }
    if head.get(EI_CLASS) != Some(&ELFCLASS64) || head.get(EI_DATA) != Some(&ELFDATA2LSB) {
        return Err(ElfError::NotLittle64);
    }
    let movable = match u16_at(head, 16) {
        Some(ET_EXEC) => false,
        Some(ET_DYN) => true,
        _ => return Err(ElfError::NotExecutable),
    };
    if u16_at(head, 18) != Some(EM_AARCH64) {
        return Err(ElfError::NotAarch64);
    }
    let field = |at| u64_at(head, at).ok_or(ElfError::TruncatedHeader);
    let (entry, phoff) = (field(24)?, field(32)?);
    let phentsize = u64::from(u16_at(head, 54).ok_or(ElfError::TruncatedHeader)?);
    let phnum = u64::from(u16_at(head, 56).ok_or(ElfError::TruncatedHeader)?);
    if phentsize < 56 {
        return Err(ElfError::HeadersTooSmall);
    }
    let mut elf = Elf {
        movable,
        entry,
        phoff,
        phnum,
        phdr: None,
        interp: None,
        segments: [Segment::default(); MAX_SEGMENTS],
        count: 0,
    };
    for i in 0..phnum {
        let at = i
            .checked_mul(phentsize)
            .and_then(|o| o.checked_add(phoff))
            .and_then(|o| usize::try_from(o).ok())
            .ok_or(ElfError::HeadersOutOfRange)?;
        let kind = u32_at(head, at).ok_or(ElfError::HeadersOutOfRange)?;
        let flags = u32_at(head, at + 4).ok_or(ElfError::HeadersOutOfRange)?;
        let word = |n: usize| u64_at(head, at + n).ok_or(ElfError::HeadersOutOfRange);
        let (offset, vaddr, filesz, memsz) = (word(8)?, word(16)?, word(32)?, word(40)?);
        let bytes_end = offset
            .checked_add(filesz)
            .ok_or(ElfError::SegmentOutOfFile)?;
        if bytes_end > file_len {
            return Err(ElfError::SegmentOutOfFile);
        }
        match kind {
            PT_INTERP => {
                if filesz == 0 || filesz > INTERP_MAX {
                    return Err(ElfError::BadInterpreterPath);
                }
                // A path in the bytes read is checked now; one past them when the caller reads it.
                if let Some(bytes) = head.get(offset as usize..bytes_end as usize) {
                    interpreter_path(bytes)?;
                }
                elf.interp = Some((offset, filesz as usize));
            }
            PT_PHDR => elf.phdr = Some(vaddr),
            PT_LOAD => {
                if filesz > memsz {
                    return Err(ElfError::SegmentOutOfFile);
                }
                if elf.count == MAX_SEGMENTS {
                    return Err(ElfError::TooManySegments);
                }
                elf.segments[elf.count] = Segment {
                    vaddr,
                    offset,
                    filesz,
                    memsz,
                    flags,
                };
                elf.count += 1;
            }
            _ => {}
        }
    }
    if elf.count == 0 {
        return Err(ElfError::NoLoadableSegment);
    }
    if !elf
        .segments()
        .iter()
        .any(|s| entry >= s.vaddr && entry - s.vaddr < s.memsz)
    {
        return Err(ElfError::EntryOutside);
    }
    Ok(elf)
}

impl Elf {
    /// The loadable segments, in the file's order.
    pub fn segments(&self) -> &[Segment] {
        &self.segments[..self.count]
    }

    /// The interpreter's path, borrowed from `head`, the first bytes of the file this was read
    /// from, when they hold it. A path past them is read at [`Elf::interpreter_at`].
    pub fn interpreter<'h>(&self, head: &'h [u8]) -> Option<&'h [u8]> {
        let (at, len) = self.interp?;
        let bytes = head.get(usize::try_from(at).ok()?..usize::try_from(at).ok()? + len)?;
        interpreter_path(bytes).ok()
    }

    /// Where the interpreter's path lies in the file: its offset and its length with the NUL, at
    /// most [`INTERP_MAX`]. The bytes read there are checked with [`interpreter_path`].
    pub fn interpreter_at(&self) -> Option<(u64, usize)> {
        self.interp
    }

    /// The lowest page and the end of the loaded segments, before placing.
    fn span(&self) -> Result<(u64, u64), ElfError> {
        let low = self.segments().iter().map(|s| s.vaddr).min().unwrap_or(0) / PAGE * PAGE;
        let mut high = 0u64;
        for s in self.segments() {
            high = high.max(
                s.vaddr
                    .checked_add(s.memsz)
                    .ok_or(ElfError::SegmentOutside)?,
            );
        }
        Ok((low, high))
    }

    /// Checks that every segment moved by `bias` lies inside `memory`.
    fn fits(&self, bias: u64, memory: (u64, u64)) -> Result<(), ElfError> {
        for s in self.segments() {
            let vaddr = s.vaddr.checked_add(bias).ok_or(ElfError::SegmentOutside)?;
            let end = vaddr.checked_add(s.memsz).ok_or(ElfError::SegmentOutside)?;
            if vaddr < memory.0 || end > memory.1 {
                return Err(ElfError::SegmentOutside);
            }
        }
        Ok(())
    }

    /// Where the program's headers are in memory once placed by `bias`: `PT_PHDR`, or the
    /// segment that holds the file's start.
    fn phdr_at(&self, bias: u64) -> Option<u64> {
        let vaddr = match self.phdr {
            Some(v) => v,
            None => {
                let first = self.segments().iter().find(|s| s.offset == 0)?;
                first.vaddr.checked_add(self.phoff)?
            }
        };
        vaddr.checked_add(bias)
    }
}

/// The interpreter's path in the bytes of its `PT_INTERP`, without the NUL that ends it: refused
/// when it is empty, longer than [`INTERP_MAX`] or holds another NUL.
pub fn interpreter_path(bytes: &[u8]) -> Result<&[u8], ElfError> {
    let path = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if path.is_empty() || bytes.len() > INTERP_MAX as usize || path.contains(&0) {
        return Err(ElfError::BadInterpreterPath);
    }
    Ok(path)
}

/// What a program's interpreter reads from the auxiliary vector about the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Aux {
    /// `AT_PHDR`: where the program's headers are in memory.
    pub phdr: u64,
    /// `AT_PHNUM`.
    pub phnum: u64,
    /// `AT_ENTRY`: the program's own entry.
    pub entry: u64,
    /// `AT_BASE`: where the interpreter is placed; 0 for a program with none.
    pub base: u64,
    /// `AT_HWCAP`: the processor features the world tells of (`crate::caps`); 0 when placed.
    pub hwcap: u64,
    /// `AT_HWCAP2`.
    pub hwcap2: u64,
}

/// A program and its interpreter, placed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    /// Where the program starts: the interpreter's entry when there is one, else its own.
    pub entry: u64,
    /// What to add to each of the program's segment addresses.
    pub bias: u64,
    /// What to add to each of the interpreter's.
    pub interp_bias: u64,
    /// The end of everything loaded: the program's break starts above it.
    pub end: u64,
    /// The auxiliary vector's words about the program.
    pub aux: Aux,
}

/// Which of `ranges` `main` goes in: a movable program in the first, a fixed one in
/// the one that holds its lowest segment. An empty range, `(0, 0)`, holds nothing.
pub fn range_for(main: &Elf, ranges: &[(u64, u64)]) -> Result<(u64, u64), ElfError> {
    if main.movable {
        return ranges.first().copied().ok_or(ElfError::SegmentOutside);
    }
    let (low, _) = main.span()?;
    ranges
        .iter()
        .copied()
        .find(|r| (r.0..r.1).contains(&low))
        .ok_or(ElfError::SegmentOutside)
}

/// Places `main`, and `interp` when `main` names one, in `memory`: a movable program at its start,
/// a fixed one where it says, the interpreter at the next 2 MiB boundary after the program.
pub fn place(main: &Elf, interp: Option<&Elf>, memory: (u64, u64)) -> Result<Placed, ElfError> {
    let (low, high) = main.span()?;
    let bias = if main.movable {
        memory.0.checked_sub(low).ok_or(ElfError::SegmentOutside)?
    } else {
        0
    };
    main.fits(bias, memory)?;
    let main_entry = main.entry + bias;
    let end = high.checked_add(bias).ok_or(ElfError::SegmentOutside)?;
    let mut aux = Aux {
        phdr: main.phdr_at(bias).unwrap_or(0),
        phnum: main.phnum,
        entry: main_entry,
        base: 0,
        hwcap: 0,
        hwcap2: 0,
    };
    let Some(interp) = interp else {
        return Ok(Placed {
            entry: main_entry,
            bias,
            interp_bias: 0,
            end,
            aux,
        });
    };
    if !interp.movable || interp.interp.is_some() {
        return Err(ElfError::InterpreterNotMovable);
    }
    let (ilow, ihigh) = interp.span()?;
    let base = end
        .checked_next_multiple_of(INTERP_ALIGN)
        .ok_or(ElfError::SegmentOutside)?;
    let ibias = base.checked_sub(ilow).ok_or(ElfError::SegmentOutside)?;
    interp.fits(ibias, memory)?;
    aux.base = base;
    Ok(Placed {
        entry: interp.entry + ibias,
        bias,
        interp_bias: ibias,
        end: ihigh.checked_add(ibias).ok_or(ElfError::SegmentOutside)?,
        aux,
    })
}

/// The stack a program starts with, written by [`write_stack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stack {
    /// The stack pointer: `argc` is there.
    pub sp: u64,
    /// Where `AT_RANDOM`'s 16 bytes are.
    pub random_at: u64,
}

/// The bytes [`write_stack`] needs for these arguments, environment and `execfn`, its alignment
/// included.
pub fn stack_len<'s>(
    args: impl Iterator<Item = &'s [u8]>,
    env: impl Iterator<Item = &'s [u8]>,
    execfn: &[u8],
) -> usize {
    let (mut strings, mut pointers) = (execfn.len() + 1, 0);
    for s in args.chain(env) {
        strings += s.len() + 1;
        pointers += 1;
    }
    // argc, the pointers, two NULs and the pairs; the random bytes, the platform; 15 to align.
    (1 + pointers + 2 + AUX_PAIRS * 2) * 8 + 16 + 8 + strings + 15
}

/// Writes a program's starting stack, the way Linux lays it out, into `out`, which is the guest's
/// `[top - out.len(), top)`: `argc`, `argv`, `envp` and the auxiliary vector from the stack
/// pointer up, then `AT_RANDOM`'s bytes, the platform, `execfn` and the strings. `args` and `env`
/// are iterated twice.
pub fn write_stack<'s, A, E>(
    out: &mut [u8],
    top: u64,
    args: A,
    env: E,
    execfn: &[u8],
    aux: &Aux,
    random: [u8; 16],
) -> Result<Stack, ElfError>
where
    A: Iterator<Item = &'s [u8]> + Clone,
    E: Iterator<Item = &'s [u8]> + Clone,
{
    let strings: usize = args
        .clone()
        .chain(env.clone())
        .map(|s| s.len() + 1)
        .sum::<usize>()
        + execfn.len()
        + 1;
    let (argc, envc) = (args.clone().count(), env.clone().count());
    let words = 1 + argc + 1 + envc + 1 + AUX_PAIRS * 2;
    let platform = b"aarch64\0";
    let room = out.len() as u64;
    let floor = top.checked_sub(room).ok_or(ElfError::StackTooBig)?;
    // The strings and fixed bytes sit at the top, 16-byte aligned below them; the words under.
    let bytes_at = top
        .checked_sub((16 + platform.len() + strings) as u64)
        .ok_or(ElfError::StackTooBig)?;
    let sp = bytes_at
        .checked_sub(words as u64 * 8)
        .map(|v| v & !15)
        .filter(|v| *v >= floor)
        .ok_or(ElfError::StackTooBig)?;
    let mut put = |at: u64, bytes: &[u8]| {
        let i = (at - floor) as usize;
        out[i..i + bytes.len()].copy_from_slice(bytes);
    };
    // The fixed bytes and the strings, upwards from `bytes_at`.
    let random_at = bytes_at;
    put(random_at, &random);
    let platform_at = random_at + 16;
    put(platform_at, platform);
    let mut at = platform_at + platform.len() as u64;
    let execfn_at = at;
    put(at, execfn);
    put(at + execfn.len() as u64, &[0]);
    at += execfn.len() as u64 + 1;
    let mut word_at = sp;
    let mut word = |w: u64| {
        let i = (word_at - floor) as usize;
        out[i..i + 8].copy_from_slice(&w.to_le_bytes());
        word_at += 8;
    };
    word(argc as u64);
    // The strings are written after the words, as `put` and `word` borrow `out` in turn.
    let mut string_at = at;
    for s in args.clone() {
        word(string_at);
        string_at += s.len() as u64 + 1;
    }
    word(0);
    for s in env.clone() {
        word(string_at);
        string_at += s.len() as u64 + 1;
    }
    word(0);
    for (key, value) in [
        (AT_PHDR, aux.phdr),
        (AT_PHENT, 56),
        (AT_PHNUM, aux.phnum),
        (AT_PAGESZ, PAGE),
        (AT_BASE, aux.base),
        (AT_FLAGS, 0),
        (AT_ENTRY, aux.entry),
        (AT_UID, 0),
        (AT_EUID, 0),
        (AT_GID, 0),
        (AT_EGID, 0),
        (AT_PLATFORM, platform_at),
        (AT_HWCAP, aux.hwcap),
        (AT_CLKTCK, 100),
        (AT_SECURE, 0),
        (AT_RANDOM, random_at),
        (AT_HWCAP2, aux.hwcap2),
        (AT_EXECFN, execfn_at),
        (AT_NULL, 0),
    ] {
        word(key);
        word(value);
    }
    for s in args.chain(env) {
        let i = (at - floor) as usize;
        out[i..i + s.len()].copy_from_slice(s);
        out[i + s.len()] = 0;
        at += s.len() as u64 + 1;
    }
    Ok(Stack { sp, random_at })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    /// A minimal ELF64 of type `kind` with one PT_LOAD of 0x40 file bytes (0x80 in memory) at
    /// `vaddr`, from offset 0x100, its entry at `vaddr`, and an optional interpreter path.
    pub(crate) fn elf(kind: u16, vaddr: u64, interp: Option<&[u8]>) -> Vec<u8> {
        let mut f = vec![0u8; 0x300];
        f[0..4].copy_from_slice(b"\x7fELF");
        f[EI_CLASS] = ELFCLASS64;
        f[EI_DATA] = ELFDATA2LSB;
        f[16..18].copy_from_slice(&kind.to_le_bytes());
        f[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        f[24..32].copy_from_slice(&vaddr.to_le_bytes());
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        let n: u16 = if interp.is_some() { 2 } else { 1 };
        f[56..58].copy_from_slice(&n.to_le_bytes());
        f[64..68].copy_from_slice(&PT_LOAD.to_le_bytes());
        f[64 + 4..64 + 8].copy_from_slice(&(PF_R | PF_X).to_le_bytes());
        f[64 + 8..64 + 16].copy_from_slice(&0x100u64.to_le_bytes());
        f[64 + 16..64 + 24].copy_from_slice(&vaddr.to_le_bytes());
        f[64 + 32..64 + 40].copy_from_slice(&0x40u64.to_le_bytes());
        f[64 + 40..64 + 48].copy_from_slice(&0x80u64.to_le_bytes());
        if let Some(path) = interp {
            f[120..124].copy_from_slice(&PT_INTERP.to_le_bytes());
            f[120 + 8..120 + 16].copy_from_slice(&0x200u64.to_le_bytes());
            f[120 + 32..120 + 40].copy_from_slice(&(path.len() as u64 + 1).to_le_bytes());
            f[0x200..0x200 + path.len()].copy_from_slice(path);
        }
        f
    }

    const MEM: (u64, u64) = (0x4020_0000, 0x4400_0000);

    fn whole(f: &[u8]) -> Result<Elf, ElfError> {
        read(f, f.len() as u64)
    }

    #[test]
    fn a_static_program_is_placed_where_it_says() {
        let main = whole(&elf(ET_EXEC, 0x4020_0000, None)).unwrap();
        let p = place(&main, None, MEM).unwrap();
        assert_eq!((p.entry, p.bias, p.aux.base), (0x4020_0000, 0, 0));
        assert_eq!(p.end, 0x4020_0080);
        assert_eq!(
            main.segments(),
            &[Segment {
                vaddr: 0x4020_0000,
                offset: 0x100,
                filesz: 0x40,
                memsz: 0x80,
                flags: PF_R | PF_X,
            }]
        );
    }

    #[test]
    fn a_position_independent_program_starts_at_the_memorys_start() {
        let main = whole(&elf(ET_DYN, 0x1000, None)).unwrap();
        let p = place(&main, None, MEM).unwrap();
        assert_eq!(p.bias, MEM.0 - 0x1000);
        assert_eq!(p.entry, MEM.0);
    }

    #[test]
    fn a_dynamic_program_gets_its_interpreter_after_it() {
        let main_file = elf(ET_DYN, 0, Some(b"/lib/ld-linux-aarch64.so.1"));
        let main = whole(&main_file).unwrap();
        assert_eq!(
            main.interpreter(&main_file),
            Some(&b"/lib/ld-linux-aarch64.so.1"[..]),
            "the path without its NUL"
        );
        let interp = whole(&elf(ET_DYN, 0x10, None)).unwrap();
        let p = place(&main, Some(&interp), MEM).unwrap();
        assert_eq!(p.bias, MEM.0);
        assert_eq!(p.aux.base, MEM.0 + (2 << 20));
        assert_eq!(p.interp_bias, p.aux.base);
        assert_eq!(
            p.entry,
            p.aux.base + 0x10,
            "the program starts in the interpreter"
        );
        assert_eq!(p.aux.entry, MEM.0, "the program's own entry is in AT_ENTRY");
        assert_eq!(p.aux.phnum, 2);
        assert_eq!(
            p.end,
            p.aux.base + 0x10 + 0x80,
            "the break starts above the interpreter"
        );
    }

    #[test]
    fn a_fixed_program_goes_in_the_range_of_its_lowest_segment_and_a_movable_one_in_the_first() {
        const LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
        let ranges = [MEM, LOW];
        let at = |kind, vaddr| whole(&elf(kind, vaddr, None)).unwrap();
        assert_eq!(range_for(&at(ET_EXEC, 0x40_0000), &ranges), Ok(LOW));
        assert_eq!(
            range_for(&at(ET_EXEC, 0x1_0000), &ranges),
            Ok(LOW),
            "Go's address"
        );
        assert_eq!(range_for(&at(ET_EXEC, MEM.0), &ranges), Ok(MEM));
        assert_eq!(range_for(&at(ET_DYN, 0), &ranges), Ok(MEM));
        for outside in [0x1000, 0xF000, 0x4000_0000] {
            assert_eq!(
                range_for(&at(ET_EXEC, outside), &ranges),
                Err(ElfError::SegmentOutside),
                "{outside:#x}"
            );
        }
        // An empty range holds nothing, and a list with none holds no program.
        assert_eq!(
            range_for(&at(ET_EXEC, 0), &[(0, 0)]),
            Err(ElfError::SegmentOutside)
        );
        assert_eq!(
            range_for(&at(ET_DYN, 0), &[]),
            Err(ElfError::SegmentOutside)
        );
    }

    #[test]
    fn an_interpreter_must_be_movable_and_name_no_interpreter() {
        let main = whole(&elf(ET_DYN, 0, Some(b"/lib/ld.so"))).unwrap();
        let fixed = whole(&elf(ET_EXEC, 0x4100_0000, None)).unwrap();
        assert_eq!(
            place(&main, Some(&fixed), MEM),
            Err(ElfError::InterpreterNotMovable)
        );
        let chained = whole(&elf(ET_DYN, 0, Some(b"/lib/other.so"))).unwrap();
        assert_eq!(
            place(&main, Some(&chained), MEM),
            Err(ElfError::InterpreterNotMovable)
        );
    }

    #[test]
    fn a_segment_outside_the_program_memory_is_refused() {
        let at = |v| place(&whole(&elf(ET_EXEC, v, None)).unwrap(), None, MEM);
        assert_eq!(at(0x4000_0000), Err(ElfError::SegmentOutside));
        assert_eq!(
            at(0x43ff_ff81),
            Err(ElfError::SegmentOutside),
            "one byte past"
        );
        assert!(at(0x43ff_ff80).is_ok(), "ends exactly at the end");
    }

    #[test]
    fn a_file_that_is_not_an_aarch64_elf_is_refused() {
        assert_eq!(whole(b"#!/bin/sh\n").err(), Some(ElfError::NotElf));
        let mut f = elf(ET_EXEC, 0x4020_0000, None);
        f[18..20].copy_from_slice(&62u16.to_le_bytes());
        assert_eq!(whole(&f).err(), Some(ElfError::NotAarch64));
        let mut short = elf(ET_EXEC, 0x4020_0000, None);
        short.truncate(100);
        assert!(whole(&short).is_err());
        let f = elf(ET_EXEC, 0x4020_0000, None);
        assert_eq!(
            read(&f, 0x120).err(),
            Some(ElfError::SegmentOutOfFile),
            "the file is shorter than its segment"
        );
    }

    /// A linker may put `PT_INTERP`'s bytes anywhere in the file, as python-build-standalone's
    /// CPython does, 70 MB in; Linux reads them there, and so does belljar.
    #[test]
    fn an_interpreter_path_past_the_bytes_read_is_found_in_the_file() {
        let f = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        let main = read(&f[..0x204], f.len() as u64).expect("the headers are in the bytes read");
        assert_eq!(main.interpreter(&f[..0x204]), None, "not in the bytes read");
        assert_eq!(main.interpreter_at(), Some((0x200, 11)));
        assert_eq!(
            interpreter_path(&f[0x200..0x200 + 11]),
            Ok(&b"/lib/ld.so"[..])
        );
        assert_eq!(main.interpreter(&f), Some(&b"/lib/ld.so"[..]));
    }

    #[test]
    fn an_empty_or_damaged_interpreter_path_is_refused() {
        assert_eq!(interpreter_path(b"\0"), Err(ElfError::BadInterpreterPath));
        assert_eq!(interpreter_path(b""), Err(ElfError::BadInterpreterPath));
        assert_eq!(
            interpreter_path(b"/lib\0/ld.so\0"),
            Err(ElfError::BadInterpreterPath)
        );
        assert_eq!(
            interpreter_path(&[b'a'; 4097]),
            Err(ElfError::BadInterpreterPath)
        );
        let mut f = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        f[0x203] = 0;
        assert_eq!(
            whole(&f).err(),
            Some(ElfError::BadInterpreterPath),
            "checked when in the bytes read"
        );
    }

    #[test]
    fn more_than_sixteen_segments_are_refused() {
        let mut f = vec![0u8; 0x1000];
        f[..0x300].copy_from_slice(&elf(ET_EXEC, 0x4020_0000, None));
        f[56..58].copy_from_slice(&17u16.to_le_bytes());
        for i in 1..17 {
            let at = 64 + i * 56;
            let (head, rest) = f.split_at_mut(at);
            rest[..56].copy_from_slice(&head[64..120]);
        }
        assert_eq!(whole(&f).err(), Some(ElfError::TooManySegments));
    }

    fn word(out: &[u8], floor: u64, at: u64) -> u64 {
        let i = (at - floor) as usize;
        u64::from_le_bytes(out[i..i + 8].try_into().unwrap())
    }

    fn string(out: &[u8], floor: u64, at: u64) -> Vec<u8> {
        let i = (at - floor) as usize;
        out[i..].iter().take_while(|b| **b != 0).copied().collect()
    }

    #[test]
    fn the_stack_holds_argc_argv_envp_and_the_auxiliary_vector() {
        let top = 0x70_0000_0000u64;
        let mut out = vec![0u8; 8192];
        let floor = top - out.len() as u64;
        let args: [&[u8]; 2] = [b"/bin/ls", b"-l"];
        let env: [&[u8]; 1] = [b"PATH=/bin"];
        let aux = Aux {
            phdr: 1,
            phnum: 2,
            entry: 3,
            base: 4,
            hwcap: 0x103,
            hwcap2: 0x1,
        };
        let s = write_stack(
            &mut out,
            top,
            args.iter().copied(),
            env.iter().copied(),
            b"/usr/bin/ls",
            &aux,
            [7; 16],
        )
        .unwrap();
        assert_eq!(s.sp % 16, 0);
        assert_eq!(word(&out, floor, s.sp), 2, "argc");
        assert_eq!(string(&out, floor, word(&out, floor, s.sp + 8)), b"/bin/ls");
        assert_eq!(string(&out, floor, word(&out, floor, s.sp + 16)), b"-l");
        assert_eq!(word(&out, floor, s.sp + 24), 0);
        assert_eq!(
            string(&out, floor, word(&out, floor, s.sp + 32)),
            b"PATH=/bin"
        );
        assert_eq!(word(&out, floor, s.sp + 40), 0);
        let mut aux_at = s.sp + 48;
        let mut found = std::collections::BTreeMap::new();
        loop {
            let (k, v) = (word(&out, floor, aux_at), word(&out, floor, aux_at + 8));
            if k == AT_NULL {
                break;
            }
            found.insert(k, v);
            aux_at += 16;
        }
        assert_eq!(found[&AT_ENTRY], 3);
        assert_eq!(found[&AT_BASE], 4);
        assert_eq!(found[&AT_HWCAP], 0x103, "the features the world tells of");
        assert_eq!(found[&AT_HWCAP2], 0x1);
        assert_eq!(found[&AT_RANDOM], s.random_at);
        let i = (s.random_at - floor) as usize;
        assert_eq!(&out[i..i + 16], &[7; 16]);
        assert_eq!(string(&out, floor, found[&AT_EXECFN]), b"/usr/bin/ls");
        assert_eq!(string(&out, floor, found[&AT_PLATFORM]), b"aarch64");
        let need = stack_len(args.iter().copied(), env.iter().copied(), b"/usr/bin/ls");
        assert!(top - s.sp <= need as u64, "stack_len is enough");
        let mut exact = vec![0u8; need];
        assert!(
            write_stack(
                &mut exact,
                top,
                args.iter().copied(),
                env.iter().copied(),
                b"/usr/bin/ls",
                &aux,
                [7; 16]
            )
            .is_ok(),
            "and fits what it says"
        );
    }

    #[test]
    fn a_stack_that_does_not_fit_is_refused() {
        let mut out = vec![0u8; 256];
        let big = [0x41u8; 300];
        let args: [&[u8]; 1] = [&big];
        assert_eq!(
            write_stack(
                &mut out,
                0x1000,
                args.iter().copied(),
                [].iter().copied(),
                b"x",
                &Aux::default(),
                [0; 16]
            ),
            Err(ElfError::StackTooBig)
        );
    }

    /// The file is untrusted: mutated headers give a program or a refusal, never a panic. A fixed
    /// xorshift sequence, so the cases are the same on every run.
    #[test]
    fn mutated_files_never_panic() {
        let base = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        let interp = whole(&elf(ET_DYN, 0x10, None)).unwrap();
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let mut f = base.clone();
            for _ in 0..(next() % 8 + 1) {
                let at = (next() % 0x240) as usize;
                f[at] = next() as u8;
            }
            if let Ok(main) = whole(&f) {
                let _ = place(&main, Some(&interp), MEM);
            }
        }
    }
}
