//! The guest's address space and its page tables. Pure: it writes bytes, and runs anywhere.
//!
//! Guest memory is two parts (ADR 0029): the sentry's block, 2 MiB at `REGION_BASE`, which holds
//! the sentry, its control and result blocks, its page tables and its stack; and the pool, 2 MiB
//! blocks at `POOL_BASE` that back the program's address space, block by block, when it is first
//! touched. The program sees its own addresses: its loaded segments and its break in `PROGRAM`,
//! its mappings in `WINDOW`, its stack below `STACK_END`. The image is mapped at its own address,
//! read-only, from its file (see `mac`), and a layer above it, for the sentry only.
//!
//! The sentry (`belljar-sentry`) holds the same addresses: a change here is a change there.

use belljar::Error;

/// The sentry's block, in the guest's physical and virtual addresses alike.
pub const REGION_BASE: u64 = 0x4000_0000;
/// The size of the sentry's block.
pub const REGION_SIZE: u64 = BLOCK;
/// The sentry's block, and its vectors' base: the vector table is first.
pub const SENTRY_BASE: u64 = REGION_BASE;
/// The sentry's entry, at the offset the sentry's build checks: right after the vector table.
pub const SENTRY_START: u64 = REGION_BASE + 0x800;
/// The control block the host writes (see `belljar-sentry`).
pub const CONTROL: u64 = 0x4010_0000;
/// The result block the sentry writes at the end of the run.
pub const RESULT: u64 = 0x4010_0100;
/// The dirty set: one bit for each pool block the world used, set by the host for the blocks it
/// loads and by the sentry for each it hands out (ADR 0029). The host zeroes those after a world.
pub const DIRTY: u64 = 0x4010_1000;
/// The wait words, a 32-bit word each, which the sentry alone writes and the host reads for a
/// wait: each pipe's change counter (ADR 0033), then each process's (ADR 0034), then the lock
/// word (ADR 0066) and the poll word (ADR 0040).
pub const WAIT_WORDS: u64 = 0x4010_6000;
/// The end of the wait words.
pub const WAIT_WORDS_END: u64 = WAIT_WORDS + 4 * belljar_linux::WAIT_WORDS as u64;
/// The page tables: the level 1 table first, then level 2 tables, each 4 KiB, to `TABLES_END`:
/// from after the wait words to the sentry's stack, 232 tables (ADR 0064).
pub const TABLES: u64 = 0x4010_8000;
/// The end of the tables, where the sentry's stack begins.
pub const TABLES_END: u64 = 0x401F_0000;
/// The most tables a world has, the level 1 table among them.
pub const MAX_TABLES: usize = ((TABLES_END - TABLES) / 0x1000) as usize;
/// How far below its block's end each of the sentry's stacks starts (ADR 0071). A stack that
/// starts at a 16 KiB boundary made an open and a close in a world 18% slower.
pub const STACK_MARGIN: u64 = 1024;
/// The top of the sentry's stack: in the 64 KiB below the sentry's block's end, [`STACK_MARGIN`]
/// under it.
pub const SENTRY_STACK_TOP: u64 = REGION_BASE + REGION_SIZE - STACK_MARGIN;
/// The top of the sentry's stack for the thread in `slot`, 1 and up: in a pool block at `slot`
/// blocks into [`SENTRY_AREA`], which only EL1 reaches (ADR 0030, ADR 0045), [`STACK_MARGIN`]
/// under its end. The first thread's is [`SENTRY_STACK_TOP`].
pub const fn thread_stack_top(slot: u32) -> u64 {
    SENTRY_AREA + (slot as u64 + 1) * BLOCK - STACK_MARGIN
}
/// Where the pool starts, in the guest's physical addresses.
pub const POOL_BASE: u64 = 0x8_0000_0000;
/// The largest pool: 32 GiB, which ends below the 36-bit physical address space.
pub const POOL_MAX: u64 = 32 << 30;
/// The program's loaded segments and its break (ADR 0029): a static program is linked here, a
/// position-independent one is placed at its start.
pub const PROGRAM: (u64, u64) = (0x4020_0000, 0x8000_0000);
/// Where a program linked low goes, such as a non-position-independent one at 0x400000, below the
/// sentry's block: its segments and break (ADR 0045). The first 2 MiB stay unbacked, so a null
/// pointer faults.
pub const PROGRAM_LOW: (u64, u64) = (0x20_0000, REGION_BASE);
/// The sentry's own memory in every space's tables, which only EL1 reaches: the stacks of its
/// threads, a block for each slot, and the pipes' block after them (ADR 0030, ADR 0033, ADR 0045).
pub const SENTRY_AREA: u64 = 0x72_0000_0000;
/// The top of the program's stack, and of its address space.
pub const STACK_END: u64 = 0x70_0000_0000;
/// The bottom of the stack: Linux's 8 MiB, which `prlimit64` reports.
pub const STACK_START: u64 = STACK_END - (8 << 20);
/// The window of the program's mappings, from the end of the image's range to below the stack and
/// a free block under it (ADR 0059).
pub const WINDOW: (u64, u64) = (IMAGE_BASE + IMAGE_MAX, STACK_START - BLOCK);
/// Where the image is mapped, read-only, in the guest's physical and virtual addresses alike: from
/// 4 GiB, below the pool (ADR 0059).
pub const IMAGE_BASE: u64 = 0x1_0000_0000;
/// The largest image a world maps: 16 level 1 entries, each a level 2 table of 2 MiB blocks, which
/// every address space shares (ADR 0059).
pub const IMAGE_MAX: u64 = 16 << 30;
/// Where a world's layer and its descriptors' paths are mapped, for EL1 only (ADR 0023).
pub const LAYER_BASE: u64 = 0xC000_0000;
/// The most a layer and its paths take: one level 1 entry of 2 MiB blocks.
pub const LAYER_MAX: u64 = 1 << 30;
/// Where the pool is mapped for EL1 in every address space, with level 1 blocks of 1 GiB, so the
/// sentry reaches any pool block from any space (ADR 0034).
pub const PHYSMAP: u64 = 0x78_0000_0000;
/// The ASID's bits in `TTBR0_EL1`: an address space's name (ADR 0034).
pub const ASID_MASK: u64 = 0xffff << 48;
/// Hypervisor.framework maps in units of the host's page, 16 KiB on Apple silicon.
pub const HOST_PAGE: u64 = 16 << 10;
/// A block: the unit of the program's page tables and of the pool.
pub const BLOCK: u64 = 2 << 20;

const BLOCK_DESC: u64 = 0b01;
const TABLE_DESC: u64 = 0b11;
const AF: u64 = 1 << 10;
/// Not global: a program's entry is of its address space's ASID alone (ADR 0034).
pub const NG: u64 = 1 << 11;
/// Inner shareable.
const SH_INNER: u64 = 0b11 << 8;
/// Access from EL0: the program's blocks and the image.
pub const AP_EL0: u64 = 1 << 6;
/// Read-only for EL0 and EL1 both (AP[2]).
const AP_RO: u64 = 1 << 7;
/// A software bit: the block is shared by a `fork` and copied when written (ADR 0038). Read-only
/// with it is the program's; read-only without it is the image's.
pub const COW: u64 = 1 << 55;
/// Not run at EL1.
pub const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
/// The output address bits of a descriptor.
const ADDRESS: u64 = 0x0000_ffff_ffff_f000;

/// The block of 2 MiB at `addr`, with its attributes.
pub fn block(addr: u64, attrs: u64) -> u64 {
    addr | BLOCK_DESC | AF | SH_INNER | attrs
}

/// The level 1 table's entry for a level 2 table at `addr`.
fn table(addr: u64) -> u64 {
    addr | TABLE_DESC
}

/// SCTLR_EL1's RES1 bits on a CPU without FEAT_ExS, with EIS (22) and EOS (11) among them.
const SCTLR_RES1: u64 = 0x30d0_0800;
/// EIS and EOS: whether taking an exception to EL1, and returning from one, synchronize context.
const SCTLR_EIS_EOS: u64 = (1 << 22) | (1 << 11);
/// M (the MMU), C, I, nTWI and nTWE; UCT (15) and UCI (26), so a program reads `CTR_EL0` and
/// cleans and invalidates caches by address, as on Linux, which a JIT does after it writes code
/// (ADR 0061). A (alignment checks) stays 0: the sentry loads unaligned.
const SCTLR_ON: u64 = 1 | (1 << 2) | (1 << 12) | (1 << 15) | (1 << 16) | (1 << 18) | (1 << 26);

/// The guest's SCTLR_EL1, for a vCPU whose ID_AA64MMFR1_EL1 is `mmfr1`.
///
/// Where the CPU has FEAT_ExS (the field ExS, bits 47 to 44, is not 0), a system call's entry to
/// the sentry and its return are not context-synchronizing events (ADR 0009): a call costs about
/// 21 ns, against 34 ns with both. The sentry writes no system register while it answers a call,
/// so nothing it does needs them; a sentry that writes one must follow it with `isb`. Without
/// FEAT_ExS the two bits are RES1 and stay set.
pub fn sctlr(mmfr1: u64) -> u64 {
    let exs = (mmfr1 >> 44) & 0xf;
    if exs != 0 {
        (SCTLR_RES1 & !SCTLR_EIS_EOS) | SCTLR_ON
    } else {
        SCTLR_RES1 | SCTLR_ON
    }
}

/// Whether `addr` is in the program's memory: its segments and break, its mappings or its stack.
pub fn in_program(addr: u64) -> bool {
    (PROGRAM.0..PROGRAM.1).contains(&addr)
        || (WINDOW.0..STACK_END).contains(&addr)
        || (PROGRAM_LOW.0..PROGRAM_LOW.1).contains(&addr)
}

fn read(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn write(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// The offset in the sentry's block of `addr`, which must lie in it.
fn in_block(addr: u64) -> usize {
    (addr - REGION_BASE) as usize
}

/// A world's page tables, as the host writes them before the run: the sentry's block, the image,
/// the layer, and the program's first blocks, each backed by the next block of the pool. The
/// sentry takes the tables over at its start, and adds to them.
pub struct Tables<'a> {
    region: &'a mut [u8],
    used: usize,
    loaded: u64,
    pool_blocks: u64,
}

impl<'a> Tables<'a> {
    /// Writes the tables of a world into `region` (the sentry's block): the sentry's block for EL1,
    /// an image of `image_len` bytes read-only, and a layer of `layer_len` bytes (0 for none, ADR
    /// 0023) for EL1. The program's blocks are added by `back`, from a pool of `pool_blocks`.
    /// Refuses an image of more than [`IMAGE_MAX`]; a layer of more than [`LAYER_MAX`] is the
    /// platform's error, as its size is the platform's own.
    pub fn write(
        region: &'a mut [u8],
        image_len: u64,
        layer_len: u64,
        pool_blocks: u64,
    ) -> Result<Tables<'a>, Error> {
        if image_len > IMAGE_MAX {
            return Err(Error::ImageTooLarge { len: image_len });
        }
        if layer_len > LAYER_MAX {
            return Err(Error::Host {
                call: "the layer does not fit its address range",
            });
        }
        // Only the level 1 table is zeroed here, and each level 2 table as it is made: zeroing the
        // whole range would touch 448 KiB the clear released (ADR 0029).
        let l1 = in_block(TABLES);
        region[l1..l1 + 0x1000].fill(0);
        let mut tables = Tables {
            region,
            used: 1,
            loaded: 0,
            pool_blocks,
        };
        // The sentry's block: EL1 reads, writes and runs it; EL0 has no access to it.
        tables.put(SENTRY_BASE, block(SENTRY_BASE, UXN))?;
        // The image: read-only for both; the program may run it, as a library's code mapped from
        // it runs in place (ADR 0027); the sentry never does.
        for i in 0..image_len.div_ceil(BLOCK) {
            let addr = IMAGE_BASE + i * BLOCK;
            tables.put(addr, block(addr, AP_EL0 | AP_RO | PXN))?;
        }
        // The layer: the sentry reads and writes it; the program has no access, and nothing runs it.
        for i in 0..layer_len.div_ceil(BLOCK) {
            let addr = LAYER_BASE + i * BLOCK;
            tables.put(addr, block(addr, PXN | UXN))?;
        }
        // The physmap: each GiB of the pool, for EL1 alone, which nothing runs (ADR 0034).
        for i in 0..(pool_blocks * BLOCK).div_ceil(1 << 30).min(POOL_MAX >> 30) {
            let at = l1 + (((PHYSMAP >> 30) + i) as usize) * 8;
            write(tables.region, at, block(POOL_BASE + (i << 30), PXN | UXN));
        }
        Ok(tables)
    }

    /// The level 2 entry's offset for `va`, with its table made if it has none.
    fn entry(&mut self, va: u64) -> Result<usize, Error> {
        let l1 = in_block(TABLES) + ((va >> 30) as usize) * 8;
        let mut desc = read(self.region, l1).unwrap_or(0);
        if desc & 0b11 != TABLE_DESC {
            if self.used == MAX_TABLES {
                return Err(Error::Host {
                    call: "the page tables are full",
                });
            }
            let at = TABLES + (self.used as u64) * 0x1000;
            self.used += 1;
            self.region[in_block(at)..in_block(at) + 0x1000].fill(0);
            desc = table(at);
            write(self.region, l1, desc);
        }
        Ok(in_block(desc & ADDRESS) + (((va >> 21) & 511) as usize) * 8)
    }

    fn put(&mut self, va: u64, desc: u64) -> Result<(), Error> {
        let at = self.entry(va)?;
        write(self.region, at, desc);
        Ok(())
    }

    /// Backs the program's block at `va` with the next block of the pool, unless it is backed.
    /// Gives the pool offset of the block. `va` must be in the program's memory.
    pub fn back(&mut self, va: u64) -> Result<u64, Error> {
        if !in_program(va) {
            return Err(Error::SegmentOutside);
        }
        let at = self.entry(va)?;
        let desc = read(self.region, at).unwrap_or(0);
        if desc & 0b11 == BLOCK_DESC {
            return Ok((desc & ADDRESS) - POOL_BASE);
        }
        if self.loaded == self.pool_blocks {
            return Err(Error::Host {
                call: "the pool is too small for the program",
            });
        }
        let offset = self.loaded * BLOCK;
        self.loaded += 1;
        write(
            self.region,
            at,
            block(POOL_BASE + offset, AP_EL0 | PXN | NG),
        );
        let dirty = in_block(DIRTY) + (offset / BLOCK / 64) as usize * 8;
        let bits = read(self.region, dirty).unwrap_or(0) | 1 << (offset / BLOCK % 64);
        write(self.region, dirty, bits);
        Ok(offset)
    }

    /// The tables written so far, the level 1 table among them: the sentry adds after them.
    pub fn used(&self) -> usize {
        self.used
    }

    /// The pool blocks the host backed: the pool's first blocks, in use when the sentry starts.
    pub fn loaded(&self) -> u64 {
        self.loaded
    }
}

/// Whether `ttbr0` names an address space the sentry may have made: a level 1 table in the
/// tables' range, whose ASID is not zero (the first space's) and is at most the most processes of
/// a world (ADR 0038).
pub fn is_space(ttbr0: u64) -> bool {
    let (table, asid) = (ttbr0 & !ASID_MASK, ttbr0 >> 48);
    (TABLES..TABLES_END).contains(&table)
        && table % 0x1000 == 0
        && (1..=belljar_linux::MAX_PROCS as u64).contains(&asid)
}

/// The pool offset of the program's address `va`, if the tables in `region` (the sentry's block)
/// map it to a block of a pool of `pool_len` bytes, from the level 1 table at `l1`: the address
/// space of the vCPU that asked, its `TTBR0_EL1` (ADR 0034). A table outside the tables' range,
/// an entry that is not the program's, or a block outside the pool gives `None`: the host trusts
/// the tables only as far as they point into the pool. A block a `fork` shares is the program's
/// for a read, and not for a write: `write` is for the host's own writes into the program's
/// memory, which the sentry made writable first (ADR 0038).
pub fn translate(region: &[u8], pool_len: u64, l1: u64, va: u64, write: bool) -> Option<u64> {
    let l1 = l1 & !ASID_MASK;
    if !in_program(va) || !(TABLES..TABLES_END).contains(&l1) || l1 % 0x1000 != 0 {
        return None;
    }
    let l1 = read(region, in_block(l1) + ((va >> 30) as usize) * 8)?;
    let l2 = l1 & ADDRESS;
    if l1 & 0b11 != TABLE_DESC || !(TABLES + 0x1000..TABLES_END).contains(&l2) {
        return None;
    }
    let desc = read(region, in_block(l2) + (((va >> 21) & 511) as usize) * 8)?;
    let ipa = desc & ADDRESS & !(BLOCK - 1);
    let shared = !write && desc & (AP_EL0 | AP_RO | COW) == AP_EL0 | AP_RO | COW;
    let program = desc & 0b11 == BLOCK_DESC && (desc & (AP_EL0 | AP_RO) == AP_EL0 || shared);
    if !program || ipa < POOL_BASE || ipa - POOL_BASE >= pool_len {
        return None;
    }
    Some(ipa - POOL_BASE + (va & (BLOCK - 1)))
}

/// The pool's pieces of `[va, va + len)`, in order, as offsets and lengths: one for each block the
/// range covers. `None` when any byte is not the program's backed memory.
pub fn pieces(
    region: &[u8],
    pool_len: u64,
    l1: u64,
    va: u64,
    len: u64,
    write: bool,
) -> Option<Vec<(usize, usize)>> {
    let end = va.checked_add(len)?;
    let mut out = Vec::new();
    let mut at = va;
    while at < end {
        let next = ((at / BLOCK) + 1) * BLOCK;
        let n = next.min(end) - at;
        let off = translate(region, pool_len, l1, at, write)?;
        out.push((off as usize, n as usize));
        at += n;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads, as most of the host's calls do; `write` is tested on its own.
    fn translate(region: &[u8], pool_len: u64, l1: u64, va: u64) -> Option<u64> {
        super::translate(region, pool_len, l1, va, false)
    }

    fn pieces(
        region: &[u8],
        pool_len: u64,
        l1: u64,
        va: u64,
        len: u64,
    ) -> Option<Vec<(usize, usize)>> {
        super::pieces(region, pool_len, l1, va, len, false)
    }

    fn region() -> Vec<u8> {
        vec![0u8; REGION_SIZE as usize]
    }

    fn entry(region: &[u8], va: u64) -> u64 {
        let l1 = read(region, in_block(TABLES) + ((va >> 30) as usize) * 8).unwrap();
        assert_eq!(l1 & 0b11, TABLE_DESC, "a level 2 table for {va:#x}");
        read(
            region,
            in_block(l1 & ADDRESS) + (((va >> 21) & 511) as usize) * 8,
        )
        .unwrap()
    }

    #[test]
    fn the_wait_words_lie_in_free_words_of_the_sentrys_block() {
        // After the clone frames (64 slots of 256 bytes from 0x4010_2000), before the tables,
        // and outside the program's memory, so no futex of the program reaches them (ADR 0033,
        // ADR 0034).
        const { assert!(WAIT_WORDS >= 0x4010_2000 + 64 * 256 && WAIT_WORDS_END <= TABLES) };
        assert!(!in_program(WAIT_WORDS) && !in_program(WAIT_WORDS_END - 4));
    }

    /// ADR 0071: no sentry stack starts at a 16 KiB boundary, the hypervisor's page, and each
    /// starts inside its own stack's block, 16-byte aligned.
    #[test]
    fn no_sentry_stack_starts_at_a_16_kib_boundary() {
        const PAGE: u64 = 16 << 10;
        let tops = [SENTRY_STACK_TOP, thread_stack_top(1), thread_stack_top(63)];
        for top in tops {
            assert_ne!(top % PAGE, 0, "{top:#x}");
            assert_eq!(top % 16, 0, "{top:#x}");
        }
        const { assert!(SENTRY_STACK_TOP > TABLES_END && SENTRY_STACK_TOP < REGION_BASE + REGION_SIZE) };
        for slot in [1, 63] {
            let block = SENTRY_AREA + u64::from(slot) * BLOCK;
            let top = thread_stack_top(slot);
            assert!(top > block && top < block + BLOCK, "{top:#x}");
        }
    }

    /// ADR 0034: the pool is mapped for EL1 at the physmap, a level 1 block for each GiB.
    #[test]
    fn the_physmap_maps_each_gib_of_the_pool_for_the_sentry_alone() {
        let mut region = region();
        // 600 blocks: 1.17 GiB, so two level 1 blocks.
        Tables::write(&mut region, BLOCK, 0, 600).unwrap();
        let l1 = |i: u64| {
            read(
                &region,
                in_block(TABLES) + ((PHYSMAP >> 30) + i) as usize * 8,
            )
        };
        for i in 0..2 {
            let e = l1(i).unwrap();
            assert_eq!(e & 0b11, BLOCK_DESC);
            assert_eq!(e & ADDRESS, POOL_BASE + (i << 30));
            assert_eq!(e & (AP_EL0 | PXN | UXN), PXN | UXN, "EL1 only, never run");
            assert_eq!(e & NG, 0, "the same in every space");
        }
        assert_eq!(l1(2), Some(0), "past the pool");
        assert!(!in_program(PHYSMAP));
        const { assert!(PHYSMAP > STACK_END && PHYSMAP + POOL_MAX <= 1 << 39) };
    }

    /// ADR 0034: translation follows the level 1 table it is given, which must be a table.
    #[test]
    fn translation_follows_the_space_of_the_vcpu_that_asked() {
        let mut region = region();
        let mut t = Tables::write(&mut region, BLOCK, 0, 8).unwrap();
        t.back(WINDOW.0).unwrap();
        // A second space: its own level 1 and level 2 tables, mapping the window's first block
        // to the pool's third.
        let (l1, l2) = (TABLES + 10 * 0x1000, TABLES + 11 * 0x1000);
        write(
            &mut region,
            in_block(l1) + (WINDOW.0 >> 30) as usize * 8,
            table(l2),
        );
        write(
            &mut region,
            in_block(l2),
            block(POOL_BASE + 2 * BLOCK, AP_EL0 | PXN | NG),
        );
        let pool = 8 * BLOCK;
        assert_eq!(translate(&region, pool, TABLES, WINDOW.0 + 1), Some(1));
        let asid = 3u64 << 48;
        assert_eq!(
            translate(&region, pool, l1 | asid, WINDOW.0 + 1),
            Some(2 * BLOCK + 1)
        );
        assert_eq!(translate(&region, pool, CONTROL, WINDOW.0), None);
        assert_eq!(translate(&region, pool, l1 + 8, WINDOW.0), None);
        assert_eq!(translate(&region, pool, TABLES_END, WINDOW.0), None);
    }

    #[test]
    fn the_tables_map_the_sentry_and_image_with_the_right_access() {
        let mut region = region();
        Tables::write(&mut region, 5 << 20, 0, 16).expect("tables");
        let sentry = entry(&region, SENTRY_BASE);
        assert_eq!(sentry & UXN, UXN, "the program does not run the sentry");
        assert_eq!(
            sentry & AP_EL0,
            0,
            "the program cannot touch the sentry's block"
        );
        let first = entry(&region, IMAGE_BASE);
        assert_eq!(first & AP_RO, AP_RO, "the image is read-only");
        assert_eq!(first & PXN, PXN, "the sentry never runs the image");
        assert_eq!(first & UXN, 0, "the program may run the image (ADR 0027)");
        assert_eq!(first & ADDRESS, IMAGE_BASE);
        assert_eq!(
            entry(&region, IMAGE_BASE + 2 * BLOCK) & ADDRESS,
            IMAGE_BASE + 2 * BLOCK
        );
        assert_eq!(entry(&region, IMAGE_BASE + 3 * BLOCK), 0, "past the image");
        assert_eq!(
            entry(&region, PROGRAM.0),
            0,
            "the program's blocks wait to be touched"
        );
    }

    /// ADR 0029: the program's blocks are backed by the pool, in order, and marked dirty.
    #[test]
    fn a_program_block_is_backed_by_the_next_pool_block_once() {
        let mut region = region();
        let mut t = Tables::write(&mut region, BLOCK, 0, 4).unwrap();
        assert_eq!(t.back(PROGRAM.0 + 5), Ok(0));
        assert_eq!(t.back(STACK_END - 1), Ok(BLOCK));
        assert_eq!(
            t.back(PROGRAM.0),
            Ok(0),
            "a backed block is not backed again"
        );
        assert_eq!(t.loaded(), 2);
        assert_eq!(
            t.used(),
            4,
            "level 1, the low gigabyte, the image, the stack's gigabyte"
        );
        assert_eq!(t.back(IMAGE_BASE), Err(Error::SegmentOutside));
        let e = entry(&region, PROGRAM.0);
        assert_eq!(e & ADDRESS, POOL_BASE);
        assert_eq!(e & AP_EL0, AP_EL0, "the program reads and writes it");
        assert_eq!(
            e & (PXN | UXN),
            PXN,
            "the program runs it; the sentry does not"
        );
        assert_eq!(read(&region, in_block(DIRTY)), Some(0b11));
    }

    #[test]
    fn a_pool_too_small_for_the_program_is_refused() {
        let mut region = region();
        let mut t = Tables::write(&mut region, BLOCK, 0, 1).unwrap();
        t.back(PROGRAM.0).unwrap();
        assert!(matches!(t.back(PROGRAM.0 + BLOCK), Err(Error::Host { .. })));
    }

    #[test]
    fn translation_follows_the_tables_into_the_pool_and_refuses_anything_else() {
        let mut region = region();
        let mut t = Tables::write(&mut region, BLOCK, 0, 8).unwrap();
        t.back(WINDOW.0).unwrap();
        t.back(WINDOW.0 + BLOCK).unwrap();
        let pool = 8 * BLOCK;
        assert_eq!(translate(&region, pool, TABLES, WINDOW.0 + 7), Some(7));
        assert_eq!(
            translate(&region, pool, TABLES, WINDOW.0 + 2 * BLOCK),
            None,
            "not backed"
        );
        assert_eq!(
            translate(&region, pool, TABLES, IMAGE_BASE),
            None,
            "not the program's"
        );
        assert_eq!(translate(&region, pool, TABLES, SENTRY_BASE), None);
        assert_eq!(
            translate(&region, BLOCK, TABLES, WINDOW.0 + BLOCK),
            None,
            "past the pool"
        );
        assert_eq!(
            pieces(&region, pool, TABLES, WINDOW.0 + BLOCK - 3, 5),
            Some(vec![(BLOCK as usize - 3, 3), (BLOCK as usize, 2)])
        );
        assert_eq!(
            pieces(&region, pool, TABLES, WINDOW.0 + BLOCK, 2 * BLOCK),
            None
        );
        assert_eq!(pieces(&region, pool, TABLES, u64::MAX - 1, 5), None);
    }

    #[test]
    fn a_block_a_fork_shares_is_read_but_never_written_by_the_host() {
        let mut region = region();
        Tables::write(&mut region, BLOCK, 0, 8).unwrap();
        let (l1, l2) = (TABLES + 10 * 0x1000, TABLES + 11 * 0x1000);
        let at = in_block(l2);
        write(
            &mut region,
            in_block(l1) + (WINDOW.0 >> 30) as usize * 8,
            table(l2),
        );
        let pool = 8 * BLOCK;
        // Read-only with the software bit: shared by a fork. Read-only without it: not the
        // program's, as the image is not.
        write(
            &mut region,
            at,
            block(POOL_BASE + BLOCK, AP_EL0 | AP_RO | COW | PXN | NG),
        );
        write(
            &mut region,
            at + 8,
            block(POOL_BASE + 2 * BLOCK, AP_EL0 | AP_RO | PXN | NG),
        );
        write(
            &mut region,
            at + 16,
            block(POOL_BASE + 3 * BLOCK, AP_EL0 | PXN | NG),
        );
        assert_eq!(translate(&region, pool, l1, WINDOW.0 + 5), Some(BLOCK + 5));
        assert_eq!(
            super::translate(&region, pool, l1, WINDOW.0 + 5, true),
            None,
            "a write"
        );
        assert_eq!(
            translate(&region, pool, l1, WINDOW.0 + BLOCK),
            None,
            "the image's kind"
        );
        assert_eq!(
            super::translate(&region, pool, l1, WINDOW.0 + 2 * BLOCK, true),
            Some(3 * BLOCK),
            "a block of one space is written"
        );
        assert_eq!(
            super::pieces(&region, pool, l1, WINDOW.0, 4, true),
            None,
            "a write across a shared block"
        );
    }

    #[test]
    fn only_a_table_in_range_with_an_asid_of_a_forked_space_is_one() {
        assert!(is_space((TABLES + 0x1000) | (1 << 48)));
        assert!(is_space((TABLES_END - 0x1000) | (64 << 48)));
        assert!(
            !is_space(TABLES + 0x1000),
            "the first space's ASID is for the first space"
        );
        assert!(!is_space((TABLES + 0x1000) | (65 << 48)), "no such ASID");
        assert!(!is_space(TABLES_END | (1 << 48)), "outside the tables");
        assert!(!is_space(CONTROL | (1 << 48)));
        assert!(!is_space((TABLES + 8) | (1 << 48)), "not aligned");
    }

    #[test]
    fn a_forged_table_address_is_not_followed() {
        let mut region = region();
        Tables::write(&mut region, BLOCK, 0, 8).unwrap();
        let l1 = in_block(TABLES) + ((WINDOW.0 >> 30) as usize) * 8;
        write(&mut region, l1, table(CONTROL));
        assert_eq!(translate(&region, 8 * BLOCK, TABLES, WINDOW.0), None);
    }

    #[test]
    fn exception_entry_and_return_synchronize_only_without_feat_exs() {
        let eis_eos = (1u64 << 22) | (1 << 11);
        assert_eq!(sctlr(0) & eis_eos, eis_eos, "RES1 without FEAT_ExS");
        assert_eq!(sctlr(1 << 44) & eis_eos, 0, "cleared with FEAT_ExS");
        for mmfr1 in [0, 1 << 44] {
            let v = sctlr(mmfr1);
            assert_eq!(v & 0b111, 0b101, "MMU and caches on, alignment checks off");
            assert_eq!(v & (1 << 12), 1 << 12, "instruction cache on");
        }
    }

    /// ADR 0023: the layer is mapped for the sentry only, and never run; no layer, no table.
    #[test]
    fn the_layer_is_the_sentrys_alone() {
        let mut region = region();
        let l1 = in_block(TABLES);
        Tables::write(&mut region, 1 << 20, 0, 1).unwrap();
        assert_eq!(read(&region, l1 + 3 * 8), Some(0), "no layer, no table");
        Tables::write(&mut region, 1 << 20, 3 << 20, 1).unwrap();
        for i in 0..2 {
            let e = entry(&region, LAYER_BASE + i * BLOCK);
            assert_eq!(e & AP_EL0, 0, "the program cannot reach the layer");
            assert_eq!(e & AP_RO, 0, "the sentry writes it");
            assert_eq!(e & (PXN | UXN), PXN | UXN, "nothing runs it");
            assert_eq!(e & ADDRESS, LAYER_BASE + i * BLOCK);
        }
        assert_eq!(entry(&region, LAYER_BASE + 2 * BLOCK), 0);
        assert!(Tables::write(&mut region, 1 << 20, LAYER_MAX + 1, 1).is_err());
    }

    #[test]
    fn an_image_over_sixteen_gib_is_refused() {
        let mut region = region();
        assert!(matches!(
            Tables::write(&mut region, IMAGE_MAX + 1, 0, 1),
            Err(Error::ImageTooLarge { len }) if len == IMAGE_MAX + 1
        ));
    }

    /// ADR 0059: an image of 16 GiB is mapped whole, block by block, with a level 2 table for each
    /// GiB, and nothing past it; one over 1 GiB by a byte takes a second table.
    #[test]
    fn an_image_of_sixteen_gib_is_mapped_whole() {
        let mut whole = region();
        let used = Tables::write(&mut whole, IMAGE_MAX, 0, 1)
            .expect("tables")
            .used();
        // The level 1 table, the sentry's block's table, and 16 for the image.
        assert_eq!(used, 2 + 16);
        for at in [0, BLOCK, (1 << 30) - BLOCK, 1 << 30, IMAGE_MAX - BLOCK] {
            let e = entry(&whole, IMAGE_BASE + at);
            assert_eq!(e & ADDRESS, IMAGE_BASE + at, "the block at {at:#x}");
            assert_eq!(
                e & (AP_EL0 | AP_RO),
                AP_EL0 | AP_RO,
                "read-only, the program's to read"
            );
        }
        let l1 = read(
            &whole,
            in_block(TABLES) + (((IMAGE_BASE + IMAGE_MAX) >> 30) as usize) * 8,
        );
        assert_eq!(l1, Some(0), "nothing past the image");
        let mut over = region();
        let used = Tables::write(&mut over, (1 << 30) + 1, 0, 1)
            .expect("tables")
            .used();
        assert_eq!(used, 2 + 2);
        assert_eq!(
            entry(&over, IMAGE_BASE + (1 << 30)) & ADDRESS,
            IMAGE_BASE + (1 << 30)
        );
        assert_eq!(entry(&over, IMAGE_BASE + (1 << 30) + BLOCK), 0);
    }

    #[test]
    fn the_windows_do_not_overlap() {
        const {
            assert!(PROGRAM.1 <= LAYER_BASE && LAYER_BASE + LAYER_MAX <= IMAGE_BASE);
            assert!(IMAGE_BASE % (1 << 30) == 0 && IMAGE_BASE + IMAGE_MAX == WINDOW.0);
            assert!(IMAGE_BASE + IMAGE_MAX <= POOL_BASE);
            assert!(PROGRAM_LOW.0 < PROGRAM_LOW.1 && PROGRAM_LOW.1 <= REGION_BASE);
            // 64 threads' stacks after the first block, then the pipes' blocks (ADR 0063).
            let pipe_blocks = belljar_linux::PIPES.div_ceil(belljar_linux::PIPES_PER_BLOCK) as u64;
            assert!(
                STACK_END <= SENTRY_AREA && SENTRY_AREA + (65 + pipe_blocks) * BLOCK <= PHYSMAP
            );
            assert!((SENTRY_AREA + (65 + pipe_blocks) * BLOCK - 1) >> 30 == SENTRY_AREA >> 30);
            assert!(SENTRY_AREA >> 30 != PHYSMAP >> 30 && SENTRY_AREA >> 30 != WINDOW.0 >> 30);
            assert!(WINDOW.1 < STACK_START && STACK_END <= 1 << 39);
            assert!(POOL_BASE + POOL_MAX <= 1 << 36);
            assert!(DIRTY + (POOL_MAX / BLOCK / 8) <= TABLES);
        }
    }
}
