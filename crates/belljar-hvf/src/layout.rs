//! The guest's address space and its page tables. Pure: it writes bytes, and runs anywhere.
//!
//! The sentry's block is the first 2 MiB of the region, and the program's blocks follow it. The
//! image is mapped at its own address, read-only, from its file (see `mac`).

use belljar::Error;

/// The region of the guest's memory: 64 MiB, one VM mapping.
pub const REGION_BASE: u64 = 0x4000_0000;
/// The size of the region.
pub const REGION_SIZE: u64 = 64 << 20;
/// The sentry's block, and its vectors' base: the vector table is first.
pub const SENTRY_BASE: u64 = REGION_BASE;
/// The sentry's entry, at the offset the sentry's build checks: right after the vector table.
pub const SENTRY_START: u64 = REGION_BASE + 0x800;
/// The control block the host writes (see `belljar-sentry`).
pub const CONTROL: u64 = 0x4010_0000;
/// The result block the sentry writes at the end of the run.
pub const RESULT: u64 = 0x4010_0100;
/// The page tables: the level 1 table, then the level 2 tables for the region and the image.
pub const TABLES: u64 = 0x4018_0000;
/// The top of the sentry's stack: the 64 KiB below the sentry's block's end.
pub const SENTRY_STACK_TOP: u64 = 0x4020_0000;
/// The program's memory: its segments and its stack, from its base to the region's end.
pub const PROGRAM: (u64, u64) = (0x4020_0000, REGION_BASE + REGION_SIZE);
/// Where the image is mapped, read-only.
pub const IMAGE_BASE: u64 = 0x8000_0000;
/// The largest image a world maps: one level 1 entry of 2 MiB blocks.
pub const IMAGE_MAX: u64 = 1 << 30;
/// Where a world's layer and its descriptors' paths are mapped, for EL1 only (ADR 0023).
pub const LAYER_BASE: u64 = 0xC000_0000;
/// The most a layer and its paths take: one level 1 entry of 2 MiB blocks.
pub const LAYER_MAX: u64 = 1 << 30;
/// Hypervisor.framework maps in units of the host's page, 16 KiB on Apple silicon.
pub const HOST_PAGE: u64 = 16 << 10;

const BLOCK: u64 = 0b01;
const TABLE: u64 = 0b11;
const AF: u64 = 1 << 10;
/// Inner shareable.
const SH_INNER: u64 = 0b11 << 8;
/// Access from EL0: the program's blocks and the image.
const AP_EL0: u64 = 1 << 6;
/// Read-only for EL0 and EL1 both (AP[2]).
const AP_RO: u64 = 1 << 7;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;

/// The block of 2 MiB at `addr`, with its attributes.
fn block(addr: u64, attrs: u64) -> u64 {
    addr | BLOCK | AF | SH_INNER | attrs
}

/// The level 1 table's entry for a level 2 table at `addr`.
fn table(addr: u64) -> u64 {
    addr | TABLE
}

/// SCTLR_EL1's RES1 bits on a CPU without FEAT_ExS, with EIS (22) and EOS (11) among them.
const SCTLR_RES1: u64 = 0x30d0_0800;
/// EIS and EOS: whether taking an exception to EL1, and returning from one, synchronize context.
const SCTLR_EIS_EOS: u64 = (1 << 22) | (1 << 11);
/// M (the MMU), C, I, nTWI and nTWE. A (alignment checks) stays 0: the sentry loads unaligned.
const SCTLR_ON: u64 = 1 | (1 << 2) | (1 << 12) | (1 << 16) | (1 << 18);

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

/// Writes the page tables of a world into `region` (the region's bytes, from `REGION_BASE`), for
/// an image of `image_len` bytes and a layer of `layer_len` bytes (0 for none, ADR 0023). Gives
/// the root of TTBR0. Refuses an image of more than 1 GiB; a layer of more is the platform's
/// error, as its size is the platform's own.
pub fn write_tables(region: &mut [u8], image_len: u64, layer_len: u64) -> Result<u64, Error> {
    if image_len > IMAGE_MAX {
        return Err(Error::ImageTooLarge { len: image_len });
    }
    if layer_len > LAYER_MAX {
        return Err(Error::Host {
            call: "the layer does not fit its address range",
        });
    }
    let l1 = (TABLES - REGION_BASE) as usize;
    let l2_region = l1 + 0x1000;
    let l2_image = l1 + 0x2000;
    let l2_layer = l1 + 0x3000;
    region[l1..l1 + 0x4000].fill(0);
    put(region, l1, 1, table(TABLES + 0x1000));
    put(region, l1, 2, table(TABLES + 0x2000));
    if layer_len > 0 {
        put(region, l1, 3, table(TABLES + 0x3000));
    }
    // The layer: the sentry reads and writes it; the program has no access, and nothing runs it.
    for i in 0..layer_len.div_ceil(2 << 20) as usize {
        let addr = LAYER_BASE + (i as u64) * (2 << 20);
        put(region, l2_layer, i, block(addr, PXN | UXN));
    }

    // The sentry's block: EL1 reads, writes and runs it; EL0 has no access to it.
    put(region, l2_region, 0, block(SENTRY_BASE, UXN));
    // The program's blocks: EL0 reads, writes and runs them; EL1 does not run them.
    let program_blocks = (REGION_SIZE / (2 << 20)) as usize;
    for i in 1..program_blocks {
        let addr = REGION_BASE + (i as u64) * (2 << 20);
        put(region, l2_region, i, block(addr, AP_EL0 | PXN));
    }
    // The image: read-only for both; the program may run it, as a library's code mapped from it
    // runs in place (ADR 0027); the sentry never does.
    for i in 0..image_len.div_ceil(2 << 20) as usize {
        let addr = IMAGE_BASE + (i as u64) * (2 << 20);
        put(region, l2_image, i, block(addr, AP_EL0 | AP_RO | PXN));
    }
    Ok(TABLES)
}

/// Writes `value` as entry `index` of the table at byte offset `table_at`.
fn put(region: &mut [u8], table_at: usize, index: usize, value: u64) {
    let at = table_at + index * 8;
    region[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

/// Translates a guest address to its offset in the region, if the region holds it.
pub fn offset(addr: u64) -> Option<usize> {
    if (REGION_BASE..REGION_BASE + REGION_SIZE).contains(&addr) {
        Some((addr - REGION_BASE) as usize)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_map_the_sentry_program_and_image_with_the_right_access() {
        let mut region = vec![0u8; REGION_SIZE as usize];
        let root = write_tables(&mut region, 5 << 20, 0).expect("tables");
        assert_eq!(root, TABLES);
        let l2 = (TABLES + 0x1000 - REGION_BASE) as usize;
        let entry = |base: usize, i: usize| {
            u64::from_le_bytes(region[base + i * 8..base + i * 8 + 8].try_into().unwrap())
        };
        let sentry = entry(l2, 0);
        assert_eq!(
            sentry & UXN,
            UXN,
            "the sentry's block is not run by the program"
        );
        assert_eq!(
            sentry & AP_EL0,
            0,
            "the program cannot touch the sentry's block"
        );
        let prog = entry(l2, 1);
        assert_eq!(prog & AP_EL0, AP_EL0);
        assert_eq!(prog & UXN, 0, "the program's block runs at EL0");
        assert_eq!(prog & PXN, PXN, "the sentry does not run program code");
        let img = (TABLES + 0x2000 - REGION_BASE) as usize;
        let first = entry(img, 0);
        assert_eq!(first & AP_RO, AP_RO, "the image is read-only");
        assert_eq!(first & PXN, PXN, "the sentry never runs the image");
        assert_eq!(first & UXN, 0, "the program may run the image (ADR 0027)");
        assert_eq!(first & 0x0000_ffff_ffe0_0000, IMAGE_BASE);
        assert_eq!(
            entry(img, 2) & 0x0000_ffff_ffe0_0000,
            IMAGE_BASE + 2 * (2 << 20),
            "the third block is the image's last block"
        );
        assert_eq!(entry(img, 3), 0, "a block past the image is not mapped");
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
        let mut region = vec![0u8; REGION_SIZE as usize];
        let l1 = (TABLES - REGION_BASE) as usize;
        let entry = |region: &[u8], base: usize, i: usize| {
            u64::from_le_bytes(region[base + i * 8..base + i * 8 + 8].try_into().unwrap())
        };
        write_tables(&mut region, 1 << 20, 0).unwrap();
        assert_eq!(entry(&region, l1, 3), 0, "no layer, no table");
        write_tables(&mut region, 1 << 20, 3 << 20).unwrap();
        assert_ne!(entry(&region, l1, 3), 0);
        let l2 = l1 + 0x3000;
        for i in 0..2 {
            let e = entry(&region, l2, i);
            assert_eq!(e & AP_EL0, 0, "the program cannot reach the layer");
            assert_eq!(e & AP_RO, 0, "the sentry writes it");
            assert_eq!(e & (PXN | UXN), PXN | UXN, "nothing runs it");
            assert_eq!(
                e & 0x0000_ffff_ffe0_0000,
                LAYER_BASE + (i as u64) * (2 << 20)
            );
        }
        assert_eq!(
            entry(&region, l2, 2),
            0,
            "a block past the layer is not mapped"
        );
        assert!(write_tables(&mut region, 1 << 20, LAYER_MAX + 1).is_err());
    }

    #[test]
    fn an_image_over_one_gib_is_refused() {
        let mut region = vec![0u8; REGION_SIZE as usize];
        assert_eq!(
            write_tables(&mut region, IMAGE_MAX + 1, 0),
            Err(Error::ImageTooLarge { len: IMAGE_MAX + 1 })
        );
    }
}
