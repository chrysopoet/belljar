//! The parts that need no hypervisor: the ELF loader, the page tables, the host's answers.

use belljar_spike_1::{
    Answer, BASE, Error, PROGRAM, SENTRY, SIZE, USER_BASE, USER_STACK, answer, build_tables,
    load_elf, load_sentry, nr, parse_output, start_offset, translate,
};

fn region() -> Vec<u8> {
    vec![0u8; SIZE]
}

#[test]
fn the_program_loads_at_its_entry() {
    let mut mem = region();
    let entry = load_elf(PROGRAM, &mut mem).unwrap();
    assert!((USER_BASE..USER_STACK).contains(&entry));
    let at = (entry - BASE) as usize;
    assert_ne!(&mem[at..at + 4], &[0, 0, 0, 0]);
}

#[test]
fn the_loader_refuses_what_is_not_a_static_aarch64_executable() {
    let mut mem = region();
    assert!(matches!(
        load_elf(b"not an elf", &mut mem),
        Err(Error::NotStaticAarch64(_))
    ));

    let mut x86 = PROGRAM.to_vec();
    x86[18] = 62;
    assert!(matches!(
        load_elf(&x86, &mut mem),
        Err(Error::NotStaticAarch64(_))
    ));

    let mut class32 = PROGRAM.to_vec();
    class32[4] = 1;
    assert!(matches!(
        load_elf(&class32, &mut mem),
        Err(Error::NotStaticAarch64(_))
    ));

    let mut shared = PROGRAM.to_vec();
    shared[16] = 3;
    assert!(matches!(
        load_elf(&shared, &mut mem),
        Err(Error::NotStaticAarch64(_))
    ));

    // The first program header made PT_INTERP: a dynamically linked program.
    let mut dynamic = PROGRAM.to_vec();
    let phoff = u64::from_le_bytes(dynamic[32..40].try_into().unwrap()) as usize;
    dynamic[phoff..phoff + 4].copy_from_slice(&3u32.to_le_bytes());
    assert!(matches!(
        load_elf(&dynamic, &mut mem),
        Err(Error::NotStaticAarch64(_))
    ));
}

#[test]
fn a_segment_outside_the_programs_block_is_refused() {
    let mut mem = region();
    let mut elf = PROGRAM.to_vec();
    let phoff = u64::from_le_bytes(elf[32..40].try_into().unwrap()) as usize;
    let phentsize = u16::from_le_bytes([elf[54], elf[55]]) as usize;
    let phnum = u16::from_le_bytes([elf[56], elf[57]]) as usize;
    let load = (0..phnum)
        .map(|i| phoff + i * phentsize)
        .find(|&ph| u32::from_le_bytes(elf[ph..ph + 4].try_into().unwrap()) == 1)
        .unwrap();
    elf[load + 16..load + 24].copy_from_slice(&BASE.to_le_bytes());
    assert!(matches!(
        load_elf(&elf, &mut mem),
        Err(Error::SegmentOutside { .. })
    ));
}

#[test]
fn the_tables_map_the_region_and_nothing_else() {
    let mut mem = region();
    build_tables(&mut mem);
    for va in [BASE, BASE + 0x1234, USER_BASE, USER_STACK - 1] {
        assert_eq!(translate(&mem, va, false), Some(va));
    }
    for va in [0, BASE - 1, USER_STACK, BASE + (1 << 30), 1 << 39] {
        assert_eq!(translate(&mem, va, false), None, "{va:#x}");
        assert_eq!(translate(&mem, va, true), None, "{va:#x}");
    }
    // The program may reach its block and not the sentry's.
    assert_eq!(translate(&mem, USER_BASE + 8, true), Some(USER_BASE + 8));
    assert_eq!(translate(&mem, BASE, true), None);
}

#[test]
fn the_sentry_fits_and_has_a_start() {
    let mut mem = region();
    load_sentry(SENTRY, &mut mem).unwrap();
    let start = start_offset(SENTRY).unwrap();
    assert!(start >= 0x800 && (start as usize) < SENTRY.len());
    assert!(matches!(
        load_sentry(&vec![0u8; 0x2_0000], &mut mem),
        Err(Error::SentryTooLarge)
    ));
}

#[test]
fn the_host_answers_what_it_knows_and_refuses_the_rest() {
    assert_eq!(answer(nr::GETPPID, [0; 3]), Ok(Answer::Return(0)));
    assert_eq!(answer(nr::EXIT_GROUP, [7, 0, 0]), Ok(Answer::Exit(7)));
    assert_eq!(
        answer(nr::WRITE, [1, USER_BASE, 10]),
        Ok(Answer::Write {
            at: (USER_BASE - BASE) as usize,
            len: 10
        })
    );
    assert_eq!(answer(nr::WRITE, [2, USER_BASE, 10]), Err(Error::BadWrite));
    assert_eq!(answer(nr::WRITE, [1, BASE, 10]), Err(Error::BadWrite));
    assert_eq!(
        answer(nr::WRITE, [1, USER_STACK - 4, 10]),
        Err(Error::BadWrite)
    );
    assert_eq!(answer(nr::WRITE, [1, u64::MAX, 10]), Err(Error::BadWrite));
    assert_eq!(answer(56, [0; 3]), Err(Error::UnknownCall { nr: 56 }));
}

#[test]
fn the_programs_output_is_read() {
    let m = parse_output(
        "{\"getpid_calls\": 1000, \"getpid_ticks\": 24, \"getppid_calls\": 10, \"getppid_ticks\": 240, \"frequency\": 24000000, \"sum\": 1000}\n",
    )
    .unwrap();
    assert!((m.getpid_ns - 1.0).abs() < 1e-9);
    assert!((m.getppid_ns - 1000.0).abs() < 1e-9);
    assert_eq!(parse_output("{}"), Err(Error::BadOutput));
    assert_eq!(parse_output("{\"frequency\": 0}"), Err(Error::BadOutput));
}
