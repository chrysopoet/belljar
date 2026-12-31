// The sentry's vectors and entry. It runs at the guest's EL1. A system call
// from the program is answered by `sentry_svc`, which either writes the result into the saved
// frame, or asks for the host's answer: then the frame's registers go to the host with `hvc #0`,
// and the host's answer comes back in x0. Anything else the sentry does not expect reports to the
// host with `hvc #1` (from the program) or `hvc #2` (unexpected), and the host ends the run. An
// abort from the program on memory it mapped and never touched is backed by `sentry_abort` and the
// instruction runs again.
//
// The frame is 32 slots of 8 bytes: x0 to x30 at 0 to 240, all of them, so a thread's `clone` can
// copy the parent's registers for the host. x19 to x28 are the callee's to keep, so
// the full restore is used for exec, signal return and interrupts.

    .section .text.vectors, "ax"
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
    b irq_lower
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

    // The table ends at 0x800. `start` is the first thing after it, at the offset the host uses.
    .balign 0x80
start:
    isb
    bl sentry_start             // the control block, the state, and the start tick
    // The program starts as `execve` starts one: no register holds what the sentry or
    // an earlier world left. The kept vCPU runs every world of a platform, and the host sets only
    // the general registers. The SIMD registers are cleared through their encodings (`movi vN.2d,
    // #0`), as in `exec_start`. The instruction caches are invalidated once, so no line of an
    // earlier world's code at the same address is run; the host cleaned the code it wrote.
    mrs x0, ctr_el0
    tbnz x0, #29, 1f            // DIC: instruction fetches see data writes
    ic ialluis
1:  dsb ish
    msr tpidr_el0, xzr
    msr s3_3_c4_c4_0, xzr       // FPCR
    msr s3_3_c4_c4_1, xzr       // FPSR
    .inst 0x6f00e400, 0x6f00e401, 0x6f00e402, 0x6f00e403
    .inst 0x6f00e404, 0x6f00e405, 0x6f00e406, 0x6f00e407
    .inst 0x6f00e408, 0x6f00e409, 0x6f00e40a, 0x6f00e40b
    .inst 0x6f00e40c, 0x6f00e40d, 0x6f00e40e, 0x6f00e40f
    .inst 0x6f00e410, 0x6f00e411, 0x6f00e412, 0x6f00e413
    .inst 0x6f00e414, 0x6f00e415, 0x6f00e416, 0x6f00e417
    .inst 0x6f00e418, 0x6f00e419, 0x6f00e41a, 0x6f00e41b
    .inst 0x6f00e41c, 0x6f00e41d, 0x6f00e41e, 0x6f00e41f
    .irp r,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30
    mov x\r, #0
    .endr
    isb
    eret                        // to the program's entry, at EL0

    .balign 0x80
    .macro save_frame
    sub sp, sp, #256
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x19, [sp, #144]
    stp x20, x21, [sp, #160]
    stp x22, x23, [sp, #176]
    stp x24, x25, [sp, #192]
    stp x26, x27, [sp, #208]
    stp x28, x29, [sp, #224]
    str x30, [sp, #240]
    .endm
irq_lower:
    save_frame
    hvc #8                      // lower the virtual IRQ before checking pending signals
    mov x0, sp
    mov x1, #1
    bl sentry_svc
    cmp x0, #1                  // a fatal signal can forward exit_group
    b.eq forward
    b 3f
sync_lower:
    save_frame
    mrs x9, esr_el1
    lsr x10, x9, #26
    cmp x10, #0x15              // EC: SVC from AArch64
    b.eq 2f
    cmp x10, #0x32              // EC: software step from EL0
    b.ne 4f
    hvc #9
    b 1f
4:
    mov x0, x9                  // an abort: a first touch is backed, else a fault or SIGSEGV
    mrs x1, far_el1
    mov x2, sp                  // saved register frame, in case a SIGSEGV handler catches it
    bl sentry_abort             // 0: backed; 1: fault; 2: caught SIGSEGV, restore full frame
    cbz x0, 1f
    cmp x0, #2
    b.eq 3f
    b fault
2:
    mov x0, sp
    mov x1, #0
    bl sentry_svc               // 0: answered, the result is in the frame; 1: forward it
    cbz x0, 1f
    cmp x0, #2                  // 2: a new program, every register from the frame
    b.eq 3f
forward:
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldr x8, [sp, #64]
    hvc #0                      // the host answers in x0
    str x0, [sp, #0]
1:
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldr x18, [sp, #144]
    ldr x29, [sp, #232]
    ldr x30, [sp, #240]
    ldp x0, x1, [sp, #0]
    add sp, sp, #256
    eret
3:
    ldr x19, [sp, #152]
    ldp x20, x21, [sp, #160]
    ldp x22, x23, [sp, #176]
    ldp x24, x25, [sp, #192]
    ldp x26, x27, [sp, #208]
    ldr x28, [sp, #224]
    b 1b
fault:
    hvc #1                      // the host reads ESR_EL1, ELR_EL1 and FAR_EL1 and ends the run

