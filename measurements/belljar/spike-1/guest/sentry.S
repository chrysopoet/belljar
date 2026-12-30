// The sentry of belljar spike 1 (belljar ADR 0002), at the guest's EL1.
// It answers getpid from memory and sends every other system call to the host with `hvc #0`.
// Any other exception is reported to the host with `hvc #1` (from EL0) or `hvc #2` (unexpected).
// The host sets every system register before the first instruction; `start` only drops to EL0.

    .section .text
    .global start

    .balign 0x800
vectors:
    // Current EL with SP_EL0: sync, irq, fiq, serror
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    // Current EL with SP_ELx
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    // Lower EL, AArch64: sync
    .balign 0x80
    b sync_lower
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    // Lower EL, AArch32
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2

    .balign 0x80
sync_lower:
    // A Linux system call clobbers only x0, so the scratch registers are saved.
    stp x9, x10, [sp, #-16]!
    mrs x9, esr_el1
    lsr x10, x9, #26
    cmp x10, #0x15          // EC: SVC from AArch64
    b.ne fault
    cmp x8, #172            // getpid: answered here, from memory
    b.ne forward
    ldr x0, pid
    ldp x9, x10, [sp], #16
    eret
forward:
    ldp x9, x10, [sp], #16
    hvc #0                  // the host answers in x0
    eret
fault:
    ldp x9, x10, [sp], #16
    hvc #1                  // the host reads ESR_EL1, ELR_EL1 and FAR_EL1 and stops

start:
    isb
    eret                    // to the program's entry, at EL0

    .balign 8
pid:
    .quad 1
