//! The program: a static aarch64 Linux ELF, read and checked before anything is mapped.

use belljar::Error;

const EI_CLASS: usize = 4;
const EI_DATA: usize = 5;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const ET_EXEC: u16 = 2;
const EM_AARCH64: u16 = 183;
const PT_LOAD: u32 = 1;
const PT_INTERP: u32 = 3;
const PT_DYNAMIC: u32 = 2;

/// One segment to load: where it goes, and where its bytes are in the file.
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
}

/// A checked program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Where it starts.
    pub entry: u64,
    /// What to load.
    pub segments: Vec<Segment>,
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
    Error::NotStaticAarch64 { reason }
}

/// Reads a static aarch64 Linux executable. `memory` is the range the program may use; every
/// segment must lie inside it.
pub fn parse(file: &[u8], memory: (u64, u64)) -> Result<Program, Error> {
    if file.get(0..4) != Some(b"\x7fELF") {
        return Err(refuse("not an ELF file"));
    }
    if file.get(EI_CLASS) != Some(&ELFCLASS64) || file.get(EI_DATA) != Some(&ELFDATA2LSB) {
        return Err(refuse("not a 64-bit little-endian file"));
    }
    if u16_at(file, 16) != Some(ET_EXEC) {
        return Err(refuse("not a static executable (ET_EXEC)"));
    }
    if u16_at(file, 18) != Some(EM_AARCH64) {
        return Err(refuse("not an aarch64 program"));
    }
    let entry = u64_at(file, 24).ok_or(refuse("truncated header"))?;
    let phoff = u64_at(file, 32).ok_or(refuse("truncated header"))? as usize;
    let phentsize = u16_at(file, 54).ok_or(refuse("truncated header"))? as usize;
    let phnum = u16_at(file, 56).ok_or(refuse("truncated header"))? as usize;
    if phentsize < 56 {
        return Err(refuse("program headers too small"));
    }
    let mut segments = Vec::new();
    for i in 0..phnum {
        let at = phoff
            .checked_add(
                i.checked_mul(phentsize)
                    .ok_or(refuse("program headers out of range"))?,
            )
            .ok_or(refuse("program headers out of range"))?;
        let kind = u32_at(file, at).ok_or(refuse("program headers out of range"))?;
        match kind {
            PT_INTERP | PT_DYNAMIC => {
                return Err(refuse("dynamically linked: only static programs run"));
            }
            PT_LOAD => {
                let seg = Segment {
                    offset: u64_at(file, at + 8).ok_or(refuse("truncated segment"))?,
                    vaddr: u64_at(file, at + 16).ok_or(refuse("truncated segment"))?,
                    filesz: u64_at(file, at + 32).ok_or(refuse("truncated segment"))?,
                    memsz: u64_at(file, at + 40).ok_or(refuse("truncated segment"))?,
                };
                let bytes_end = seg
                    .offset
                    .checked_add(seg.filesz)
                    .ok_or(refuse("segment out of file"))?;
                if bytes_end > file.len() as u64 || seg.filesz > seg.memsz {
                    return Err(refuse("segment out of file"));
                }
                let mem_end = seg
                    .vaddr
                    .checked_add(seg.memsz)
                    .ok_or(Error::SegmentOutside)?;
                if seg.vaddr < memory.0 || mem_end > memory.1 {
                    return Err(Error::SegmentOutside);
                }
                segments.push(seg);
            }
            _ => {}
        }
    }
    if !segments
        .iter()
        .any(|s| entry >= s.vaddr && entry < s.vaddr + s.memsz)
    {
        return Err(refuse("the entry is not in a loaded segment"));
    }
    Ok(Program { entry, segments })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal ELF64 with one PT_LOAD segment at `vaddr`, and optional extra header kinds.
    fn elf(vaddr: u64, extra: Option<u32>) -> Vec<u8> {
        let mut f = vec![0u8; 0x200];
        f[0..4].copy_from_slice(b"\x7fELF");
        f[EI_CLASS] = ELFCLASS64;
        f[EI_DATA] = ELFDATA2LSB;
        f[16..18].copy_from_slice(&ET_EXEC.to_le_bytes());
        f[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        f[24..32].copy_from_slice(&vaddr.to_le_bytes());
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        let n: u16 = if extra.is_some() { 2 } else { 1 };
        f[56..58].copy_from_slice(&n.to_le_bytes());
        let ph = |f: &mut Vec<u8>, at: usize, kind: u32| {
            f[at..at + 4].copy_from_slice(&kind.to_le_bytes());
        };
        ph(&mut f, 64, PT_LOAD);
        f[64 + 8..64 + 16].copy_from_slice(&0x100u64.to_le_bytes());
        f[64 + 16..64 + 24].copy_from_slice(&vaddr.to_le_bytes());
        f[64 + 32..64 + 40].copy_from_slice(&0x40u64.to_le_bytes());
        f[64 + 40..64 + 48].copy_from_slice(&0x80u64.to_le_bytes());
        if let Some(kind) = extra {
            ph(&mut f, 120, kind);
        }
        f
    }

    const MEM: (u64, u64) = (0x4020_0000, 0x4400_0000);

    #[test]
    fn a_static_program_loads_its_segment() {
        let p = parse(&elf(0x4020_0000, None), MEM).expect("static");
        assert_eq!(p.entry, 0x4020_0000);
        assert_eq!(
            p.segments,
            vec![Segment {
                vaddr: 0x4020_0000,
                offset: 0x100,
                filesz: 0x40,
                memsz: 0x80
            }]
        );
    }

    #[test]
    fn a_dynamic_program_is_refused_by_name() {
        assert_eq!(
            parse(&elf(0x4020_0000, Some(PT_INTERP)), MEM),
            Err(Error::NotStaticAarch64 {
                reason: "dynamically linked: only static programs run"
            })
        );
    }

    #[test]
    fn a_segment_outside_the_program_memory_is_refused() {
        assert_eq!(
            parse(&elf(0x4000_0000, None), MEM),
            Err(Error::SegmentOutside)
        );
        assert_eq!(
            parse(&elf(0x43ff_ff81, None), MEM),
            Err(Error::SegmentOutside),
            "one byte past the end"
        );
        assert!(
            parse(&elf(0x43ff_ff80, None), MEM).is_ok(),
            "ends exactly at the end"
        );
    }

    #[test]
    fn a_file_that_is_not_an_aarch64_elf_is_refused() {
        assert!(matches!(
            parse(b"#!/bin/sh\n", MEM),
            Err(Error::NotStaticAarch64 { .. })
        ));
        let mut f = elf(0x4020_0000, None);
        f[18..20].copy_from_slice(&62u16.to_le_bytes());
        assert_eq!(
            parse(&f, MEM),
            Err(Error::NotStaticAarch64 {
                reason: "not an aarch64 program"
            })
        );
        let mut short = elf(0x4020_0000, None);
        short.truncate(100);
        assert!(parse(&short, MEM).is_err());
    }
}
