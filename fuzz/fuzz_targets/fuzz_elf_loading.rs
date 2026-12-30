#![no_main]

use belljar_linux::elf::{self, Aux, Elf, PAGE};
use belljar_linux::script;
use libfuzzer_sys::fuzz_target;

const MEMORY: (u64, u64) = (0x4020_0000, 0x4400_0000);
const LOW: (u64, u64) = (0x10000, 0x4010_0000);

fn exercise_elf(elf: &Elf, head: &[u8]) {
    let _ = elf.interpreter(head);
    let _ = elf.interpreter_at();
    let _ = elf::range_for(elf, &[MEMORY, LOW]);
    if let Ok(placed) = elf::place(elf, None, MEMORY) {
        let args: [&[u8]; 2] = [b"/bin/prog", b"--flag"];
        let env: [&[u8]; 1] = [b"PATH=/bin"];
        let need = elf::stack_len(args.into_iter(), env.into_iter(), b"/bin/prog");
        let mut stack = vec![0u8; need.min(64 * 1024)];
        let _ = elf::write_stack(
            &mut stack,
            0x4400_0000,
            args.into_iter(),
            env.into_iter(),
            b"/bin/prog",
            &placed.aux,
            [0x5a; 16],
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let _ = script(data);
    let _ = elf::interpreter_path(data);
    let len = data.len() as u64;
    if let Ok(main) = elf::read(data, len) {
        exercise_elf(&main, data);
        let _ = elf::place(&main, Some(&main), MEMORY);
    }
    if let Ok(main) = elf::read(data, len.saturating_add(PAGE * 4)) {
        exercise_elf(&main, data);
    }
    // Exercise write_stack with small and edge-case buffers.
    let mut small = [0u8; 256];
    let _ = elf::write_stack(
        &mut small,
        0x4400_0000,
        core::iter::once(data),
        core::iter::empty(),
        b"/bin/x",
        &Aux::default(),
        [0; 16],
    );
});
