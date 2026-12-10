//! The program: an aarch64 Linux ELF, read and checked before anything is mapped. A static
//! executable is loaded where it says; a position-independent one is placed at the start of the
//! program's memory; a dynamically linked one also gets its interpreter, read from the image and
//! placed after it on a 2 MiB boundary (ADR 0027).

use belljar::Error;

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
/// The longest interpreter path read: Linux's own limit is the page.
const INTERP_MAX: u64 = 4096;
/// The interpreter's place after the program: the next 2 MiB boundary.
const INTERP_ALIGN: u64 = 2 << 20;
/// The page Linux maps segments in.
const PAGE: u64 = 4096;

/// Which file a segment's bytes come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// The program's own file.
    Program,
    /// The interpreter's file, from the image.
    Interpreter,
}

/// One segment to load: where it goes, and where its bytes are in its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    /// Its guest address.
    pub vaddr: u64,
    /// Its offset in the file.
    pub offset: u64,
    /// Its bytes in the file.
    pub filesz: u64,
    /// Its size in memory, at least `filesz`; the rest is zero.
    pub memsz: u64,
    /// The file it comes from.
    pub from: From,
}

/// What a dynamically linked program's interpreter reads from the auxiliary vector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aux {
    /// `AT_PHDR`: where the program's headers are in memory.
    pub phdr: u64,
    /// `AT_PHNUM`.
    pub phnum: u64,
    /// `AT_ENTRY`: the program's own entry.
    pub entry: u64,
    /// `AT_BASE`: where the interpreter is placed; 0 for a static program.
    pub base: u64,
}

/// A checked program, placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Where the vCPU starts: the interpreter's entry when there is one, else the program's.
    pub entry: u64,
    /// What to load.
    pub segments: Vec<Segment>,
    /// The auxiliary vector's words about the program.
    pub aux: Aux,
}

/// An ELF file's header and loadable segments, not yet placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elf {
    /// Position-independent (`ET_DYN`): placed by the loader.
    pub movable: bool,
    entry: u64,
    phoff: u64,
    phnum: u64,
    phdr: Option<u64>,
    /// The interpreter's path, when the program names one.
    pub interp: Option<Vec<u8>>,
    segments: Vec<Segment>,
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn refuse(reason: &'static str) -> Error {
    Error::NotAarch64Program { reason }
}

/// Reads an aarch64 Linux ELF's header and program headers. The file is untrusted: every offset
/// is checked, and nothing panics.
pub fn read(file: &[u8], from: From) -> Result<Elf, Error> {
    if file.get(0..4) != Some(b"\x7fELF") {
        return Err(refuse("not an ELF file"));
    }
    if file.get(EI_CLASS) != Some(&ELFCLASS64) || file.get(EI_DATA) != Some(&ELFDATA2LSB) {
        return Err(refuse("not a 64-bit little-endian file"));
    }
    let movable = match u16_at(file, 16) {
        Some(ET_EXEC) => false,
        Some(ET_DYN) => true,
        _ => return Err(refuse("not an executable (ET_EXEC or ET_DYN)")),
    };
    if u16_at(file, 18) != Some(EM_AARCH64) {
        return Err(refuse("not an aarch64 program"));
    }
    let entry = u64_at(file, 24).ok_or(refuse("truncated header"))?;
    let phoff = u64_at(file, 32).ok_or(refuse("truncated header"))?;
    let phentsize = u16_at(file, 54).ok_or(refuse("truncated header"))? as u64;
    let phnum = u16_at(file, 56).ok_or(refuse("truncated header"))? as u64;
    if phentsize < 56 {
        return Err(refuse("program headers too small"));
    }
    let mut elf = Elf {
        movable,
        entry,
        phoff,
        phnum,
        phdr: None,
        interp: None,
        segments: Vec::new(),
    };
    for i in 0..phnum {
        let at = i
            .checked_mul(phentsize)
            .and_then(|o| o.checked_add(phoff))
            .and_then(|o| usize::try_from(o).ok())
            .ok_or(refuse("program headers out of range"))?;
        let kind = u32_at(file, at).ok_or(refuse("program headers out of range"))?;
        let field = |n: usize| u64_at(file, at + n).ok_or(refuse("truncated segment"));
        let (offset, vaddr, filesz, memsz) = (field(8)?, field(16)?, field(32)?, field(40)?);
        let bytes_end = offset
            .checked_add(filesz)
            .ok_or(refuse("segment out of file"))?;
        if bytes_end > file.len() as u64 {
            return Err(refuse("segment out of file"));
        }
        match kind {
            PT_INTERP => {
                if filesz == 0 || filesz > INTERP_MAX {
                    return Err(refuse("the interpreter's path is empty or too long"));
                }
                let path = &file[offset as usize..bytes_end as usize];
                // The path ends with its NUL, which is not part of it.
                let path = path.strip_suffix(&[0]).unwrap_or(path);
                if path.contains(&0) {
                    return Err(refuse("the interpreter's path holds a NUL"));
                }
                elf.interp = Some(path.to_vec());
            }
            PT_PHDR => elf.phdr = Some(vaddr),
            PT_LOAD => {
                if filesz > memsz {
                    return Err(refuse("segment out of file"));
                }
                elf.segments.push(Segment {
                    vaddr,
                    offset,
                    filesz,
                    memsz,
                    from,
                });
            }
            _ => {}
        }
    }
    if elf.segments.is_empty() {
        return Err(refuse("no loadable segment"));
    }
    if !elf
        .segments
        .iter()
        .any(|s| entry >= s.vaddr && entry - s.vaddr < s.memsz)
    {
        return Err(refuse("the entry is not in a loaded segment"));
    }
    Ok(elf)
}

impl Elf {
    /// The lowest page and the end of the loaded segments, before placing.
    fn span(&self) -> Result<(u64, u64), Error> {
        let low = self.segments.iter().map(|s| s.vaddr).min().unwrap_or(0) / PAGE * PAGE;
        let mut high = 0u64;
        for s in &self.segments {
            high = high.max(s.vaddr.checked_add(s.memsz).ok_or(Error::SegmentOutside)?);
        }
        Ok((low, high))
    }

    /// The segments moved by `bias`, each checked to lie inside `memory`.
    fn placed(&self, bias: u64, memory: (u64, u64)) -> Result<Vec<Segment>, Error> {
        self.segments
            .iter()
            .map(|s| {
                let vaddr = s.vaddr.checked_add(bias).ok_or(Error::SegmentOutside)?;
                let end = vaddr.checked_add(s.memsz).ok_or(Error::SegmentOutside)?;
                if vaddr < memory.0 || end > memory.1 {
                    return Err(Error::SegmentOutside);
                }
                Ok(Segment { vaddr, ..*s })
            })
            .collect()
    }

    /// Where the program's headers are in memory once placed by `bias`: `PT_PHDR`, or the
    /// segment that holds the file's start.
    fn phdr_at(&self, bias: u64) -> Option<u64> {
        let vaddr = match self.phdr {
            Some(v) => v,
            None => {
                let first = self.segments.iter().find(|s| s.offset == 0)?;
                first.vaddr.checked_add(self.phoff)?
            }
        };
        vaddr.checked_add(bias)
    }
}

/// Reads and places the program. A program that names an interpreter is given the bytes of that
/// file by `interpreter`, which finds it in the image; it is placed after the program on a 2 MiB
/// boundary. Every segment must lie inside `memory`.
pub fn load<'a>(
    file: &[u8],
    memory: (u64, u64),
    interpreter: impl FnOnce(&[u8]) -> Result<&'a [u8], Error>,
) -> Result<(Program, Option<&'a [u8]>), Error> {
    let main = read(file, From::Program)?;
    let (low, high) = main.span()?;
    // A movable program starts at the memory's start; a fixed one where it says.
    let bias = if main.movable {
        memory.0.checked_sub(low).ok_or(Error::SegmentOutside)?
    } else {
        0
    };
    let mut segments = main.placed(bias, memory)?;
    let main_entry = main.entry + bias;
    let phdr = main.phdr_at(bias).unwrap_or(0);
    let Some(path) = &main.interp else {
        let aux = Aux {
            phdr,
            phnum: main.phnum,
            entry: main_entry,
            base: 0,
        };
        return Ok((
            Program {
                entry: main_entry,
                segments,
                aux,
            },
            None,
        ));
    };
    let bytes = interpreter(path)?;
    let interp = read(bytes, From::Interpreter)?;
    if !interp.movable || interp.interp.is_some() {
        return Err(refuse(
            "the interpreter is not a position-independent static object",
        ));
    }
    let (ilow, _) = interp.span()?;
    let end = high.checked_add(bias).ok_or(Error::SegmentOutside)?;
    let base = end
        .checked_next_multiple_of(INTERP_ALIGN)
        .ok_or(Error::SegmentOutside)?;
    let ibias = base.checked_sub(ilow).ok_or(Error::SegmentOutside)?;
    segments.extend(interp.placed(ibias, memory)?);
    let aux = Aux {
        phdr,
        phnum: main.phnum,
        entry: main_entry,
        base,
    };
    Ok((
        Program {
            entry: interp.entry + ibias,
            segments,
            aux,
        },
        Some(bytes),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal ELF64 of type `kind` with one PT_LOAD of 0x40 file bytes (0x80 in memory) at
    /// `vaddr`, from offset 0x100, its entry at `vaddr`, and optional extra headers: an
    /// interpreter path, a PT_PHDR.
    fn elf(kind: u16, vaddr: u64, interp: Option<&[u8]>) -> Vec<u8> {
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

    fn no_interp(_: &[u8]) -> Result<&'static [u8], Error> {
        panic!("a static program asks for no interpreter")
    }

    #[test]
    fn a_static_program_loads_its_segment_where_it_says() {
        let (p, interp) = load(&elf(ET_EXEC, 0x4020_0000, None), MEM, no_interp).expect("static");
        assert!(interp.is_none());
        assert_eq!(p.entry, 0x4020_0000);
        assert_eq!(
            p.segments,
            vec![Segment {
                vaddr: 0x4020_0000,
                offset: 0x100,
                filesz: 0x40,
                memsz: 0x80,
                from: From::Program,
            }]
        );
        assert_eq!(p.aux.base, 0);
        assert_eq!(p.aux.entry, 0x4020_0000);
    }

    #[test]
    fn a_position_independent_program_starts_at_the_memorys_start() {
        let (p, _) = load(&elf(ET_DYN, 0x1000, None), MEM, no_interp).expect("pie");
        assert_eq!(p.segments[0].vaddr, MEM.0 + 0x1000 - 0x1000);
        assert_eq!(p.entry, MEM.0);
    }

    #[test]
    fn a_dynamic_program_gets_its_interpreter_after_it() {
        let interp = elf(ET_DYN, 0x10, None);
        let main = elf(ET_DYN, 0, Some(b"/lib/ld-linux-aarch64.so.1"));
        let mut asked = Vec::new();
        let (p, bytes) = load(&main, MEM, |path| {
            asked = path.to_vec();
            Ok(&interp[..])
        })
        .expect("dynamic");
        assert_eq!(
            asked, b"/lib/ld-linux-aarch64.so.1",
            "the path without its NUL"
        );
        assert_eq!(bytes, Some(&interp[..]));
        // The program at the start; the interpreter at the next 2 MiB boundary after it.
        assert_eq!(p.segments[0].vaddr, MEM.0);
        assert_eq!(p.segments[1].from, From::Interpreter);
        assert_eq!(p.segments[1].vaddr, MEM.0 + (2 << 20) + 0x10);
        assert_eq!(p.aux.base, MEM.0 + (2 << 20));
        assert_eq!(
            p.entry,
            p.aux.base + 0x10,
            "the vCPU starts in the interpreter"
        );
        assert_eq!(p.aux.entry, MEM.0, "the program's own entry is in AT_ENTRY");
        assert_eq!(p.aux.phnum, 2);
    }

    #[test]
    fn an_interpreter_that_is_not_found_is_the_finders_error() {
        let main = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        let missing = Error::InterpreterNotFound {
            path: "/lib/ld.so".into(),
        };
        let got = load(&main, MEM, |_| Err(missing.clone()));
        assert_eq!(got.err(), Some(missing));
    }

    #[test]
    fn an_interpreter_must_be_movable_and_name_no_interpreter() {
        let main = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        let fixed = elf(ET_EXEC, 0x4100_0000, None);
        assert!(matches!(
            load(&main, MEM, |_| Ok(&fixed[..])),
            Err(Error::NotAarch64Program { .. })
        ));
        let chained = elf(ET_DYN, 0, Some(b"/lib/other.so"));
        assert!(matches!(
            load(&main, MEM, |_| Ok(&chained[..])),
            Err(Error::NotAarch64Program { .. })
        ));
    }

    #[test]
    fn a_segment_outside_the_program_memory_is_refused() {
        assert_eq!(
            load(&elf(ET_EXEC, 0x4000_0000, None), MEM, no_interp).err(),
            Some(Error::SegmentOutside)
        );
        assert_eq!(
            load(&elf(ET_EXEC, 0x43ff_ff81, None), MEM, no_interp).err(),
            Some(Error::SegmentOutside),
            "one byte past the end"
        );
        assert!(
            load(&elf(ET_EXEC, 0x43ff_ff80, None), MEM, no_interp).is_ok(),
            "ends exactly at the end"
        );
    }

    #[test]
    fn a_file_that_is_not_an_aarch64_elf_is_refused() {
        assert!(matches!(
            read(b"#!/bin/sh\n", From::Program),
            Err(Error::NotAarch64Program { .. })
        ));
        let mut f = elf(ET_EXEC, 0x4020_0000, None);
        f[18..20].copy_from_slice(&62u16.to_le_bytes());
        assert_eq!(
            read(&f, From::Program),
            Err(Error::NotAarch64Program {
                reason: "not an aarch64 program"
            })
        );
        let mut short = elf(ET_EXEC, 0x4020_0000, None);
        short.truncate(100);
        assert!(read(&short, From::Program).is_err());
    }

    /// The file is untrusted: mutated headers give a program or a refusal, never a panic. A fixed
    /// xorshift sequence, so the cases are the same on every run.
    #[test]
    fn mutated_files_never_panic() {
        let base = elf(ET_DYN, 0, Some(b"/lib/ld.so"));
        let interp = elf(ET_DYN, 0x10, None);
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
            let _ = load(&f, MEM, |_| Ok(&interp[..]));
        }
    }
}
