//! belljar spike 1 (belljar ADR 0002): a sentry at the guest's EL1 on Hypervisor.framework.
//!
//! The parts that need no hypervisor are here and tested on every system: the layout of guest
//! memory, the ELF loader, the page tables and the host's answers to what the sentry forwards.
//! The run itself is in [`vm`], on macOS on Apple silicon only.

#![warn(missing_docs)]

use std::fmt;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub mod vm;

/// The guest program, a static aarch64 Linux ELF built by `build.rs`.
pub const PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/program.elf"));
/// The start-time guest: it exits at once (ADR 0006).
pub const EXIT_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/exit.elf"));
/// The SVE check: one SVE instruction (ADR 0006, open question 2).
pub const SVE_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/svecheck.elf"));
/// One plain SME instruction (RDSVL), for the EL2 question (ADR 0006).
pub const SME_INSN_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/smecheck.elf"));
/// RDVL inside streaming SVE mode, for the EL2 question (ADR 0006).
pub const STREAM_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/streamcheck.elf"));
/// The control: one undefined instruction, whose fault class is known (ADR 0006, open question 2).
pub const UNDEF_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/undefcheck.elf"));
/// The page check: reads the host's value from the extra page, writes it back plus one (ADR 0006, open
/// question 1).
pub const PAGE_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/pagecheck.elf"));
/// The streaming-state check: streaming mode and Z0 across a call the host answers (ADR 0006).
pub const KEEP_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/streamkeep.elf"));
/// The touch probe: writes one byte every `stride` bytes (given in `x0`) over the big region
/// (ADR 0006, open question 1).
pub const TOUCH_PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/touch.elf"));
/// The sentry, a flat binary linked at [`SENTRY_BASE`]: the vector table first, then `start`.
pub const SENTRY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sentry.bin"));

/// The guest's one region of memory: its physical address, which is also its virtual address.
pub const BASE: u64 = 0x4000_0000;
/// The size of the region: two blocks of 2 MiB.
pub const SIZE: usize = 4 << 20;
/// Where the sentry is loaded; its vector table is at this address.
pub const SENTRY_BASE: u64 = BASE;
/// The level 1 page table; the level 2 table follows it.
pub const TABLES: u64 = BASE + 0x1_0000;
/// The top of the sentry's stack.
pub const SENTRY_STACK: u64 = BASE + 0x2_0000;
/// The first byte of the program's block, which EL0 may read, write and execute.
pub const USER_BASE: u64 = BASE + 0x20_0000;
/// The top of the program's stack: the end of the region.
pub const USER_STACK: u64 = BASE + SIZE as u64;
/// Bytes kept for the program's stack, below [`USER_STACK`], that a segment may not use.
pub const STACK_RESERVE: u64 = 0x4_0000;

/// The guest-physical address of the extra page: 4 KiB past the end of the region, so on a 4 KiB
/// boundary that is not a 16 KiB one (ADR 0006, open question 1).
pub const EXTRA_IPA: u64 = USER_STACK + 0x1000;
/// The extra page's size.
pub const EXTRA_SIZE: usize = 0x1000;
/// What the host writes at the start of the extra page; the page check exits 0 when it reads it.
pub const MAGIC: u64 = 0xb311_a700_0000_0006;

/// The guest-physical (and virtual) address of the big region the touch probe writes: 2 GiB, the
/// third level 1 entry.
pub const BIG_IPA: u64 = 0x8000_0000;
/// The big region's size: 64 MiB, 32 blocks of 2 MiB.
pub const BIG_SIZE: usize = 64 << 20;

/// The translation granule of the guest's own page tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granule {
    /// 4 KiB pages: level 1 and level 2 tables, 2 MiB blocks.
    K4,
    /// 16 KiB pages: level 1, 2 and 3 tables, 16 KiB pages.
    K16,
}

/// TCR_EL1 for `granule`: T0SZ 25 (39-bit), walks cached write-back, inner shareable, no TTBR1 walks,
/// 36-bit physical addresses, and TG0 for the granule.
pub fn tcr(granule: Granule) -> u64 {
    let tg0 = match granule {
        Granule::K4 => 0,
        Granule::K16 => 0b10 << 14,
    };
    25 | (1 << 8) | (1 << 10) | (3 << 12) | tg0 | (1 << 23) | (1 << 32)
}

/// What the spike can fail with. Matched by variant, never by text.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// The program is not a static aarch64 Linux executable.
    NotStaticAarch64(&'static str),
    /// A segment of the program falls outside the program's block.
    SegmentOutside {
        /// Its virtual address.
        vaddr: u64,
        /// Its size in memory.
        memsz: u64,
    },
    /// The sentry does not fit below the page tables.
    SentryTooLarge,
    /// The program made a system call the host does not answer.
    UnknownCall {
        /// The Linux system call number.
        nr: u64,
    },
    /// The program wrote outside its memory, or to a file other than standard output.
    BadWrite,
    /// An exception the sentry does not handle.
    GuestFault {
        /// The `hvc` immediate the sentry used: 1 from EL0, 2 unexpected; or the exit syndrome.
        kind: u64,
        /// The exception syndrome.
        esr: u64,
        /// Where it happened.
        elr: u64,
        /// The faulting address.
        far: u64,
    },
    /// Hypervisor.framework refused a call.
    Hypervisor {
        /// The function.
        call: &'static str,
        /// Its return code.
        code: i32,
    },
    /// The guest's output was not the JSON the program writes.
    BadOutput,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotStaticAarch64(why) => write!(f, "not a static aarch64 Linux program: {why}"),
            Error::SegmentOutside { vaddr, memsz } => {
                write!(
                    f,
                    "segment at {vaddr:#x} of {memsz} bytes is outside the program's block"
                )
            }
            Error::SentryTooLarge => write!(f, "the sentry does not fit below the page tables"),
            Error::UnknownCall { nr } => write!(f, "system call {nr} is not answered"),
            Error::BadWrite => write!(f, "a write outside the program's memory or standard output"),
            Error::GuestFault {
                kind,
                esr,
                elr,
                far,
            } => write!(
                f,
                "guest exception {kind}: esr {esr:#x} at {elr:#x}, address {far:#x}"
            ),
            Error::Hypervisor { call, code } => write!(f, "{call} returned {code:#x}"),
            Error::BadOutput => write!(f, "the program's output is not its JSON"),
        }
    }
}

impl std::error::Error for Error {}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;

/// Loads the program's segments into `mem`, the guest region at [`BASE`], and gives its entry.
/// Only a static aarch64 executable whose segments fit in the program's block is accepted.
pub fn load_elf(elf: &[u8], mem: &mut [u8]) -> Result<u64, Error> {
    if elf.len() < 64 || &elf[..4] != b"\x7fELF" {
        return Err(Error::NotStaticAarch64("no ELF header"));
    }
    if elf[4] != 2 || elf[5] != 1 {
        return Err(Error::NotStaticAarch64("not 64-bit little-endian"));
    }
    if u16_at(elf, 16) != 2 {
        return Err(Error::NotStaticAarch64("not an executable"));
    }
    if u16_at(elf, 18) != 183 {
        return Err(Error::NotStaticAarch64("not aarch64"));
    }
    let entry = u64_at(elf, 24);
    let phoff = u64_at(elf, 32) as usize;
    let phentsize = u16_at(elf, 54) as usize;
    let phnum = u16_at(elf, 56) as usize;
    if phentsize < 56
        || phoff
            .checked_add(phentsize * phnum)
            .is_none_or(|e| e > elf.len())
    {
        return Err(Error::NotStaticAarch64("program headers out of the file"));
    }
    let limit = USER_STACK - STACK_RESERVE;
    let mut loaded = false;
    for i in 0..phnum {
        let ph = &elf[phoff + i * phentsize..];
        let kind = u32_at(ph, 0);
        if kind == PT_INTERP || kind == PT_DYNAMIC {
            return Err(Error::NotStaticAarch64("dynamically linked"));
        }
        if kind != PT_LOAD {
            continue;
        }
        let offset = u64_at(ph, 8) as usize;
        let vaddr = u64_at(ph, 16);
        let filesz = u64_at(ph, 32) as usize;
        let memsz = u64_at(ph, 40);
        let inside = vaddr >= USER_BASE && vaddr.checked_add(memsz).is_some_and(|e| e <= limit);
        if !inside || filesz as u64 > memsz {
            return Err(Error::SegmentOutside { vaddr, memsz });
        }
        if offset.checked_add(filesz).is_none_or(|e| e > elf.len()) {
            return Err(Error::NotStaticAarch64("segment out of the file"));
        }
        let at = (vaddr - BASE) as usize;
        mem[at..at + filesz].copy_from_slice(&elf[offset..offset + filesz]);
        mem[at + filesz..at + memsz as usize].fill(0);
        loaded = true;
    }
    if !loaded {
        return Err(Error::NotStaticAarch64("no loadable segment"));
    }
    if !(USER_BASE..limit).contains(&entry) {
        return Err(Error::SegmentOutside {
            vaddr: entry,
            memsz: 0,
        });
    }
    Ok(entry)
}

/// Loads the sentry at the start of the region.
pub fn load_sentry(sentry: &[u8], mem: &mut [u8]) -> Result<(), Error> {
    if sentry.len() > (TABLES - BASE) as usize {
        return Err(Error::SentryTooLarge);
    }
    mem[..sentry.len()].copy_from_slice(sentry);
    Ok(())
}

/// The offset of the sentry's `start` in its binary: the first instruction after the vectors and
/// the handler, found as the `isb` that begins it.
pub fn start_offset(sentry: &[u8]) -> Option<u64> {
    const ISB: u32 = 0xd503_3fdf;
    (0x800..sentry.len())
        .step_by(4)
        .find(|&at| u32_at(sentry, at) == ISB)
        .map(|at| at as u64)
}

const VALID: u64 = 1;
const TABLE: u64 = 1 << 1;
const AF: u64 = 1 << 10;
const SH_INNER: u64 = 3 << 8;
const AP_EL0: u64 = 1 << 6;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;

/// The level 1 and level 2 tables (4 KiB granule, 39-bit addresses) that map the region onto
/// itself and nothing else: the sentry's block for EL1 only and not executable at EL0, the
/// program's block for EL0 and not executable at EL1. Written into `mem` at [`TABLES`].
pub fn build_tables(mem: &mut [u8]) -> [u64; 3] {
    let l1 = (TABLES - BASE) as usize;
    let l2 = l1 + 0x1000;
    mem[l1..l2 + 0x1000].fill(0);
    let l1_entry = (TABLES + 0x1000) | TABLE | VALID;
    let sentry_block = BASE | AF | SH_INNER | UXN | VALID;
    let user_block = USER_BASE | AF | SH_INNER | AP_EL0 | PXN | VALID;
    let l1_index = (BASE >> 30) as usize;
    mem[l1 + l1_index * 8..l1 + l1_index * 8 + 8].copy_from_slice(&l1_entry.to_le_bytes());
    mem[l2..l2 + 8].copy_from_slice(&sentry_block.to_le_bytes());
    mem[l2 + 8..l2 + 16].copy_from_slice(&user_block.to_le_bytes());
    [l1_entry, sentry_block, user_block]
}

/// [`build_tables`], and a level 3 table that maps the extra page at [`EXTRA_IPA`] for EL0, read and
/// write, executable at no level. Gives the level 2 entry and the page entry.
pub fn build_tables_extra(mem: &mut [u8]) -> [u64; 2] {
    build_tables(mem);
    let l2 = (TABLES - BASE) as usize + 0x1000;
    let l3_at = TABLES + 0x2000;
    let l3 = (l3_at - BASE) as usize;
    mem[l3..l3 + 0x1000].fill(0);
    let l2_entry = l3_at | TABLE | VALID;
    let l2_index = ((EXTRA_IPA >> 21) & 0x1ff) as usize;
    mem[l2 + l2_index * 8..l2 + l2_index * 8 + 8].copy_from_slice(&l2_entry.to_le_bytes());
    let page = EXTRA_IPA | AF | SH_INNER | AP_EL0 | PXN | UXN | TABLE | VALID;
    let l3_index = ((EXTRA_IPA >> 12) & 0x1ff) as usize;
    mem[l3 + l3_index * 8..l3 + l3_index * 8 + 8].copy_from_slice(&page.to_le_bytes());
    [l2_entry, page]
}

/// [`build_tables`], and a second level 2 table that maps the big region at [`BIG_IPA`] in 2 MiB
/// blocks for EL0, read and write, executable at no level. Gives the level 1 entry.
pub fn build_tables_big(mem: &mut [u8]) -> u64 {
    build_tables(mem);
    let l1 = (TABLES - BASE) as usize;
    let l2_at = TABLES + 0x3000;
    let l2 = (l2_at - BASE) as usize;
    mem[l2..l2 + 0x1000].fill(0);
    let l1_entry = l2_at | TABLE | VALID;
    mem[l1 + ((BIG_IPA >> 30) & 0x1ff) as usize * 8..][..8]
        .copy_from_slice(&l1_entry.to_le_bytes());
    for i in 0..(BIG_SIZE >> 21) {
        let block = (BIG_IPA + ((i as u64) << 21)) | AF | SH_INNER | AP_EL0 | PXN | UXN | VALID;
        mem[l2 + (((BIG_IPA >> 21) & 0x1ff) as usize + i) * 8..][..8]
            .copy_from_slice(&block.to_le_bytes());
    }
    l1_entry
}

/// The level 1, 2 and 3 tables for a 16 KiB granule and 39-bit addresses, at [`TABLES`], that map
/// the region onto itself in 16 KiB pages with the same rights as [`build_tables`]; with `extra`, also
/// the 16 KiB page that holds [`EXTRA_IPA`], for EL0. Gives the level 1 and level 2 entries.
pub fn build_tables_16k(mem: &mut [u8], extra: bool) -> [u64; 2] {
    const PAGE: u64 = 0x4000;
    let l1 = (TABLES - BASE) as usize;
    let l2 = l1 + PAGE as usize;
    let l3 = l2 + PAGE as usize;
    mem[l1..l3 + PAGE as usize].fill(0);
    let l1_entry = (TABLES + PAGE) | TABLE | VALID;
    let l2_entry = (TABLES + 2 * PAGE) | TABLE | VALID;
    mem[l1 + ((BASE >> 36) & 0x7) as usize * 8..][..8].copy_from_slice(&l1_entry.to_le_bytes());
    mem[l2 + ((BASE >> 25) & 0x7ff) as usize * 8..][..8].copy_from_slice(&l2_entry.to_le_bytes());
    let end = if extra { USER_STACK + PAGE } else { USER_STACK };
    let mut va = BASE;
    while va < end {
        let rights = if va < USER_BASE {
            UXN
        } else if va < USER_STACK {
            AP_EL0 | PXN
        } else {
            AP_EL0 | PXN | UXN
        };
        let page = va | AF | SH_INNER | rights | TABLE | VALID;
        mem[l3 + ((va >> 14) & 0x7ff) as usize * 8..][..8].copy_from_slice(&page.to_le_bytes());
        va += PAGE;
    }
    [l1_entry, l2_entry]
}

/// Translates a virtual address through the 16 KiB-granule tables in `mem`, at EL0 (`user`) or EL1.
/// Gives the physical address, or `None` when it is not mapped for that level.
pub fn translate_16k(mem: &[u8], va: u64, user: bool) -> Option<u64> {
    if va >> 39 != 0 {
        return None;
    }
    let mask = 0x0000_ffff_ffff_c000;
    let e1 = u64_at(
        mem,
        (TABLES - BASE) as usize + ((va >> 36) & 0x7) as usize * 8,
    );
    if e1 & 3 != 3 {
        return None;
    }
    let l2 = (e1 & mask).checked_sub(BASE)? as usize;
    let e2 = u64_at(mem, l2 + ((va >> 25) & 0x7ff) as usize * 8);
    if e2 & 3 != 3 {
        return None;
    }
    let l3 = (e2 & mask).checked_sub(BASE)? as usize;
    let e3 = u64_at(mem, l3 + ((va >> 14) & 0x7ff) as usize * 8);
    if e3 & 3 != 3 || (user && e3 & AP_EL0 == 0) {
        return None;
    }
    Some((e3 & mask) | (va & 0x3fff))
}

/// Translates a virtual address through the tables in `mem`, as the guest's MMU would at EL0
/// (`user`) or EL1. Gives the physical address, or `None` when it is not mapped for that level.
pub fn translate(mem: &[u8], va: u64, user: bool) -> Option<u64> {
    if va >> 39 != 0 {
        return None;
    }
    let l1 = (TABLES - BASE) as usize;
    let e1 = u64_at(mem, l1 + ((va >> 30) & 0x1ff) as usize * 8);
    if e1 & 3 != 3 {
        return None;
    }
    let l2 = (e1 & 0x0000_ffff_ffff_f000).checked_sub(BASE)? as usize;
    let e2 = u64_at(mem, l2 + ((va >> 21) & 0x1ff) as usize * 8);
    if e2 & 3 == 3 {
        let l3 = (e2 & 0x0000_ffff_ffff_f000).checked_sub(BASE)? as usize;
        let e3 = u64_at(mem, l3 + ((va >> 12) & 0x1ff) as usize * 8);
        if e3 & 3 != 3 || (user && e3 & AP_EL0 == 0) {
            return None;
        }
        return Some((e3 & 0x0000_ffff_ffff_f000) | (va & 0xfff));
    }
    if e2 & 3 != 1 || (user && e2 & AP_EL0 == 0) {
        return None;
    }
    Some((e2 & 0x0000_ffff_ffe0_0000) | (va & 0x1f_ffff))
}

/// What the host does with a system call the sentry forwarded.
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// Give this value back in `x0`, and continue.
    Return(u64),
    /// Copy these bytes of guest memory to standard output, give their length back, and continue.
    Write {
        /// Offset in the region.
        at: usize,
        /// Length.
        len: usize,
    },
    /// The program ended, with this status.
    Exit(u64),
}

/// Linux aarch64 system call numbers the host answers.
pub mod nr {
    /// `write`.
    pub const WRITE: u64 = 64;
    /// `exit`.
    pub const EXIT: u64 = 93;
    /// `exit_group`.
    pub const EXIT_GROUP: u64 = 94;
    /// `getppid`.
    pub const GETPPID: u64 = 173;
}

/// Answers a system call the sentry forwarded: `getppid`, `write` to standard output, `exit` and
/// `exit_group`. Any other call is refused.
pub fn answer(nr: u64, args: [u64; 3]) -> Result<Answer, Error> {
    match nr {
        nr::GETPPID => Ok(Answer::Return(0)),
        nr::WRITE => {
            let [fd, addr, len] = args;
            let inside =
                addr >= USER_BASE && addr.checked_add(len).is_some_and(|e| e <= USER_STACK);
            if fd != 1 || !inside {
                return Err(Error::BadWrite);
            }
            Ok(Answer::Write {
                at: (addr - BASE) as usize,
                len: len as usize,
            })
        }
        nr::EXIT | nr::EXIT_GROUP => Ok(Answer::Exit(args[0])),
        nr => Err(Error::UnknownCall { nr }),
    }
}

/// What the program measured, from its output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// Nanoseconds of one `getpid`, answered by the sentry.
    pub getpid_ns: f64,
    /// Nanoseconds of one `getppid`, answered by the host.
    pub getppid_ns: f64,
}

fn field(json: &str, name: &str) -> Option<u64> {
    let key = format!("\"{name}\": ");
    let at = json.find(&key)? + key.len();
    let digits: String = json[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Reads the JSON the guest program writes.
pub fn parse_output(json: &str) -> Result<Measured, Error> {
    let get = |n| field(json, n).ok_or(Error::BadOutput);
    let freq = get("frequency")? as f64;
    if freq == 0.0 {
        return Err(Error::BadOutput);
    }
    let per = |ticks: u64, calls: u64| ticks as f64 * 1e9 / freq / calls.max(1) as f64;
    Ok(Measured {
        getpid_ns: per(get("getpid_ticks")?, get("getpid_calls")?),
        getppid_ns: per(get("getppid_ticks")?, get("getppid_calls")?),
    })
}
