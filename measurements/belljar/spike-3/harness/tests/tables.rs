//! The page tables of the page-size probe (ADR 0006, open question 1), checked without a hypervisor.

use belljar_spike_3::{
    BASE, EXTRA_IPA, Granule, SIZE, TABLES, USER_BASE, USER_STACK, build_tables, build_tables_16k,
    build_tables_big, build_tables_extra, tcr, translate, translate_16k,
};

fn region() -> Vec<u8> {
    vec![0u8; SIZE]
}

#[test]
fn the_tcr_names_the_granule_in_tg0() {
    assert_eq!((tcr(Granule::K4) >> 14) & 0b11, 0b00);
    assert_eq!((tcr(Granule::K16) >> 14) & 0b11, 0b10);
    assert_eq!(
        tcr(Granule::K4) & !(0b11 << 14),
        tcr(Granule::K16) & !(0b11 << 14)
    );
}

#[test]
fn the_4k_tables_map_the_extra_page_for_el0_only_with_it() {
    let mut mem = region();
    build_tables(&mut mem);
    assert_eq!(translate(&mem, EXTRA_IPA, true), None);
    build_tables_extra(&mut mem);
    assert_eq!(translate(&mem, EXTRA_IPA + 8, true), Some(EXTRA_IPA + 8));
    assert_eq!(translate(&mem, EXTRA_IPA + 0x1000, true), None);
    assert_eq!(translate(&mem, USER_BASE, true), Some(USER_BASE));
    assert_eq!(translate(&mem, BASE, true), None);
}

#[test]
fn the_16k_tables_map_the_region_with_the_same_rights() {
    let mut mem = region();
    build_tables_16k(&mut mem, false);
    for va in [BASE, BASE + 0x3fff, TABLES, USER_BASE - 8] {
        assert_eq!(translate_16k(&mem, va, false), Some(va));
        assert_eq!(
            translate_16k(&mem, va, true),
            None,
            "{va:#x} is the sentry's"
        );
    }
    for va in [USER_BASE, USER_BASE + 0x4123, USER_STACK - 8] {
        assert_eq!(translate_16k(&mem, va, true), Some(va));
    }
    assert_eq!(translate_16k(&mem, EXTRA_IPA, true), None);
    assert_eq!(translate_16k(&mem, BASE - 0x4000, false), None);
}

#[test]
fn the_16k_tables_with_the_extra_page_reach_it_from_el0() {
    let mut mem = region();
    build_tables_16k(&mut mem, true);
    assert_eq!(
        translate_16k(&mem, EXTRA_IPA + 8, true),
        Some(EXTRA_IPA + 8)
    );
    assert_eq!(translate_16k(&mem, USER_STACK + 0x4000, true), None);
}

#[test]
fn the_16k_tables_fit_below_the_sentry_stack() {
    // Three 16 KiB tables from TABLES; the sentry's stack grows down from BASE + 0x2_0000.
    const { assert!(TABLES + 3 * 0x4000 < BASE + 0x2_0000) };
    const { assert!(TABLES.is_multiple_of(0x4000)) };
}

#[test]
fn the_big_region_is_mapped_for_el0_in_2_mib_blocks() {
    use belljar_spike_3::{BIG_IPA, BIG_SIZE};
    let mut mem = region();
    build_tables_big(&mut mem);
    assert_eq!(translate(&mem, BIG_IPA, true), Some(BIG_IPA));
    let last = BIG_IPA + BIG_SIZE as u64 - 1;
    assert_eq!(translate(&mem, last, true), Some(last));
    assert_eq!(translate(&mem, last + 1, true), None);
    assert_eq!(translate(&mem, USER_BASE, true), Some(USER_BASE));
}
