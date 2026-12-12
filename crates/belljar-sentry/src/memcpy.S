// The sentry's memcpy (ADR 0082), in place of compiler_builtins' one, which the strict-align
// soft-float target builds as a loop of one 8-byte load and store a step. This one moves 64 bytes
// a step with four ldp and four stp of the general registers, then 8 bytes, then single bytes.
// Every address the sentry reaches is Normal memory (MAIR_EL1 index 0) and SCTLR_EL1.A is clear,
// so an access need not be aligned. It uses no SIMD register: a call keeps the program's. The
// ranges do not overlap, as memcpy's contract says; x0, the destination, is returned as it came.

    .section .text.memcpy, "ax"
    .global memcpy
    .type memcpy, %function
    .balign 64
memcpy:
    mov     x3, x0
    cmp     x2, #64
    b.lo    2f
1:  ldp     x4, x5, [x1]
    ldp     x6, x7, [x1, #16]
    ldp     x8, x9, [x1, #32]
    ldp     x10, x11, [x1, #48]
    add     x1, x1, #64
    stp     x4, x5, [x3]
    stp     x6, x7, [x3, #16]
    stp     x8, x9, [x3, #32]
    stp     x10, x11, [x3, #48]
    add     x3, x3, #64
    sub     x2, x2, #64
    cmp     x2, #64
    b.hs    1b
2:  cmp     x2, #8
    b.lo    4f
3:  ldr     x4, [x1], #8
    str     x4, [x3], #8
    sub     x2, x2, #8
    cmp     x2, #8
    b.hs    3b
4:  cbz     x2, 6f
5:  ldrb    w4, [x1], #1
    strb    w4, [x3], #1
    subs    x2, x2, #1
    b.ne    5b
6:  ret
    .size memcpy, . - memcpy
