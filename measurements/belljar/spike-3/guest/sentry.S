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
    b.eq getpid
    // 0x1000 + n: the sentry reads ID register n of the table below, at EL1, and returns it.
    sub x10, x8, #0x1000
    cmp x10, #6
    b.hs forward
    adr x9, idregs
    add x9, x9, x10, lsl #5
    br x9
getpid:
    ldp x9, x10, [sp], #16
    ldr x0, pid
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

// One entry per ID register, 32 bytes each, in the order the program asks for them:
// 0 ID_AA64PFR0_EL1, 1 ID_AA64PFR1_EL1, 2 ID_AA64ISAR0_EL1, 3 ID_AA64ISAR1_EL1,
// 4 ID_AA64MMFR0_EL1, 5 ID_AA64MMFR1_EL1.
    .macro IDREG reg
    .balign 32
    mrs x0, \reg
    ldp x9, x10, [sp], #16
    eret
    .endm

    .balign 32
idregs:
    IDREG S3_0_C0_C4_0
    IDREG S3_0_C0_C4_1
    IDREG S3_0_C0_C6_0
    IDREG S3_0_C0_C6_1
    IDREG S3_0_C0_C7_0
    IDREG S3_0_C0_C7_1
