//! The first program: an aarch64 Linux ELF the caller gives, read, checked and placed with
//! `belljar_linux::elf`, the rules the sentry's `execve` follows too. This
//! adapter gives the host's error type, and the interpreter's bytes from the image.

use belljar::Error;
use belljar_linux::elf::{self as rules, ElfError};

pub use belljar_linux::elf::Aux;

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
    /// Its ELF `p_flags` (`PF_R`, `PF_W`, `PF_X`).
    pub flags: u32,
    /// The file it comes from.
    pub from: From,
}

impl Segment {
    /// Linux `PROT_*` bits corresponding to `self.flags`.
    pub fn prot(&self) -> u64 {
        let mut bits = 0u64;
        if self.flags & rules::PF_R != 0 {
            bits |= belljar_linux::heap::prot::READ;
        }
        if self.flags & rules::PF_W != 0 {
            bits |= belljar_linux::heap::prot::WRITE;
        }
        if self.flags & rules::PF_X != 0 {
            bits |= belljar_linux::heap::prot::EXEC;
        }
        bits
    }
}

/// A checked program, placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Where the vCPU starts: the interpreter's entry when there is one, else the program's.
    pub entry: u64,
    /// What to load.
    pub segments: Vec<Segment>,
    /// The memory the program was placed in: one of the ranges `load` was given.
    pub range: (u64, u64),
    /// The auxiliary vector's words about the program.
    pub aux: Aux,
}

/// The host's error for a file the rules refuse.
fn error(e: ElfError) -> Error {
    match e {
        ElfError::SegmentOutside => Error::SegmentOutside,
        other => Error::NotAarch64Program {
            reason: other.reason(),
        },
    }
}

/// Checks that `file` is a program belljar loads, before anything is mapped.
pub fn check(file: &[u8]) -> Result<(), Error> {
    rules::read(file, file.len() as u64)
        .map(|_| ())
        .map_err(error)
}

/// Reads and places the program. A program that names an interpreter is given the bytes of that
/// file by `interpreter`, which finds it in the image; it is placed after the program on a 2 MiB
/// boundary. Every segment must lie inside the one of `memory` that the program's rules pick: a
/// movable program in the first, a fixed one in the range that holds its lowest segment.
pub fn load<'a>(
    file: &[u8],
    memory: &[(u64, u64)],
    interpreter: impl FnOnce(&[u8]) -> Result<&'a [u8], Error>,
) -> Result<(Program, Option<&'a [u8]>), Error> {
    let main = rules::read(file, file.len() as u64).map_err(error)?;
    let (interp, bytes) = match main.interpreter(file) {
        Some(path) => {
            let bytes = interpreter(path)?;
            (
                Some(rules::read(bytes, bytes.len() as u64).map_err(error)?),
                Some(bytes),
            )
        }
        None => (None, None),
    };
    let range = rules::range_for(&main, memory).map_err(error)?;
    let placed = rules::place(&main, interp.as_ref(), range).map_err(error)?;
    let moved = |s: &rules::Segment, bias: u64, from| Segment {
        vaddr: s.vaddr + bias,
        offset: s.offset,
        filesz: s.filesz,
        memsz: s.memsz,
        flags: s.flags,
        from,
    };
    let mut segments: Vec<Segment> = main
        .segments()
        .iter()
        .map(|s| moved(s, placed.bias, From::Program))
        .collect();
    if let Some(interp) = &interp {
        segments.extend(
            interp
                .segments()
                .iter()
                .map(|s| moved(s, placed.interp_bias, From::Interpreter)),
        );
    }
    Ok((
        Program {
            entry: placed.entry,
            segments,
            range,
            aux: placed.aux,
        },
        bytes,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal ELF64 of type `kind` with one PT_LOAD at `vaddr`, as in `belljar_linux::elf`'s
    /// tests, with an optional interpreter path.
    fn elf(kind: u16, vaddr: u64, interp: Option<&[u8]>) -> Vec<u8> {
        let mut f = vec![0u8; 0x300];
        f[0..4].copy_from_slice(b"\x7fELF");
        f[4] = 2;
        f[5] = 1;
        f[16..18].copy_from_slice(&kind.to_le_bytes());
        f[18..20].copy_from_slice(&183u16.to_le_bytes());
        f[24..32].copy_from_slice(&vaddr.to_le_bytes());
        f[32..40].copy_from_slice(&64u64.to_le_bytes());
        f[54..56].copy_from_slice(&56u16.to_le_bytes());
        let n: u16 = if interp.is_some() { 2 } else { 1 };
        f[56..58].copy_from_slice(&n.to_le_bytes());
        f[64..68].copy_from_slice(&1u32.to_le_bytes());
        f[64 + 4..64 + 8].copy_from_slice(&5u32.to_le_bytes());
        f[64 + 8..64 + 16].copy_from_slice(&0x100u64.to_le_bytes());
        f[64 + 16..64 + 24].copy_from_slice(&vaddr.to_le_bytes());
        f[64 + 32..64 + 40].copy_from_slice(&0x40u64.to_le_bytes());
        f[64 + 40..64 + 48].copy_from_slice(&0x80u64.to_le_bytes());
        if let Some(path) = interp {
            f[120..124].copy_from_slice(&3u32.to_le_bytes());
            f[120 + 8..120 + 16].copy_from_slice(&0x200u64.to_le_bytes());
            f[120 + 32..120 + 40].copy_from_slice(&(path.len() as u64 + 1).to_le_bytes());
            f[0x200..0x200 + path.len()].copy_from_slice(path);
        }
        f
    }

    const MEM: (u64, u64) = (0x4020_0000, 0x4400_0000);

    #[test]
    fn a_dynamic_program_gets_its_interpreter_from_the_finder_after_it() {
        let interp = elf(3, 0x10, None);
        let main = elf(3, 0, Some(b"/lib/ld-linux-aarch64.so.1"));
        let mut asked = Vec::new();
        let (p, bytes) = load(&main, &[MEM], |path| {
            asked = path.to_vec();
            Ok(&interp[..])
        })
        .expect("dynamic");
        assert_eq!(asked, b"/lib/ld-linux-aarch64.so.1");
        assert_eq!(bytes, Some(&interp[..]));
        assert_eq!(p.segments[0].vaddr, MEM.0);
        assert_eq!(p.segments[1].from, From::Interpreter);
        assert_eq!(p.segments[1].vaddr, MEM.0 + (2 << 20) + 0x10);
        assert_eq!(p.entry, p.aux.base + 0x10);
    }

    #[test]
    fn a_fixed_program_goes_where_its_lowest_segment_is_and_a_movable_one_in_the_first_range() {
        const LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
        let ranges = [MEM, LOW];
        let (fixed, _) = load(&elf(2, 0x40_0000, None), &ranges, |_| unreachable!()).expect("low");
        assert_eq!((fixed.range, fixed.segments[0].vaddr), (LOW, 0x40_0000));
        let (go, _) = load(&elf(2, 0x1_0000, None), &ranges, |_| unreachable!()).expect("64 KiB");
        assert_eq!((go.range, go.segments[0].vaddr), (LOW, 0x1_0000));
        let (fixed, _) = load(&elf(2, MEM.0, None), &ranges, |_| unreachable!()).expect("high");
        assert_eq!(fixed.range, MEM);
        let (movable, _) = load(&elf(3, 0, None), &ranges, |_| unreachable!()).expect("movable");
        assert_eq!((movable.range, movable.segments[0].vaddr), (MEM, MEM.0));
        // Below both, and in the gap between them, is outside.
        for at in [0x1000, 0x4000_0000] {
            assert_eq!(
                load(&elf(2, at, None), &ranges, |_| unreachable!()).err(),
                Some(Error::SegmentOutside)
            );
        }
    }

    #[test]
    fn a_dynamic_program_linked_low_has_its_interpreter_after_it_in_the_same_range() {
        const LOW: (u64, u64) = (0x1_0000, 0x4000_0000);
        let interp = elf(3, 0x10, None);
        let main = elf(2, 0x40_0000, Some(b"/lib/ld.so"));
        let (p, _) = load(&main, &[MEM, LOW], |_| Ok(&interp[..])).expect("low dynamic");
        assert_eq!(p.range, LOW);
        assert!(p.segments[1].vaddr >= 0x60_0000 && p.segments[1].vaddr < LOW.1);
    }

    #[test]
    fn an_interpreter_that_is_not_found_is_the_finders_error() {
        let main = elf(3, 0, Some(b"/lib/ld.so"));
        let missing = Error::InterpreterNotFound {
            path: "/lib/ld.so".into(),
        };
        assert_eq!(
            load(&main, &[MEM], |_| Err(missing.clone())).err(),
            Some(missing)
        );
    }

    #[test]
    fn the_rules_refusals_become_the_hosts_errors() {
        assert_eq!(
            check(b"#!/bin/sh\n"),
            Err(Error::NotAarch64Program {
                reason: "not an ELF file"
            })
        );
        assert_eq!(
            load(&elf(2, 0x4000_0000, None), &[MEM], |_| unreachable!()).err(),
            Some(Error::SegmentOutside)
        );
    }
}
