// The sentry of belljar tuning 1, at the guest's EL1: spike 1's sentry with three more ways to reach the host.
//   getpid (172)  answered here, from memory
//   1000          arguments through the mailbox: x8, x0..x2 stored at MBOX, `hvc #3`, x0 loaded from MBOX+32
//   1001          a null `hvc #4`: the host only resumes
//   1002          the ring: arguments stored at RING, a sequence number published, a host thread polls and
//                 answers; the sentry spins until the answer's sequence number matches. No exit, unless the
//                 host thread has parked (the word at RING+128): then `hvc #5` first, and the host wakes it
//   999           the floor: `eret` at the vector, with nothing saved and nothing checked
//   any other     `hvc #0`, the host reads x8 and x0..x2 with hv_vcpu_get_reg, as in spike 1
// Any other exception goes to the host with `hvc #1` (from EL0) or `hvc #2` (unexpected).

    .equ MBOX, 0x40008000
    .equ RING, 0x40009000

    .section .text
    .global start

    .balign 0x800
vectors:
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    cmp x8, #999                // the floor: answered at the vector, nothing saved, nothing checked
    b.ne sync_lower
    eret
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
    .balign 0x80
    hvc #2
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
    stp x9, x10, [sp, #-32]!
    stp x11, x12, [sp, #16]
    mrs x9, esr_el1
    lsr x10, x9, #26
    cmp x10, #0x15
    b.ne fault
    cmp x8, #172
    b.eq getpid
    cmp x8, #1000
    b.eq mailbox
    cmp x8, #1001
    b.eq null
    cmp x8, #1002
    b.eq ring
    ldp x11, x12, [sp, #16]
    ldp x9, x10, [sp], #32
    hvc #0
    eret
getpid:
    ldr x0, pid
    b out
mailbox:
    ldr x9, =MBOX
    stp x8, x0, [x9]
    stp x1, x2, [x9, #16]
    hvc #3
    ldr x0, [x9, #32]
    b out
null:
    hvc #4
    b out
ring:
    ldr x9, =RING
    str x0, [x9, #8]            // the argument
    ldr x10, [x9]
    add x10, x10, #1
    stlr x10, [x9]              // publish the request's sequence number
    add x11, x9, #128           // the host thread parked: wake it with `hvc #5`
    ldar x11, [x11]
    cbz x11, 2f
    hvc #5
2:  add x12, x9, #64            // the answer's sequence number, on its own cache line
1:  ldar x11, [x12]
    cmp x11, x10
    b.ne 1b
    ldr x0, [x9, #72]
    b out
out:
    ldp x11, x12, [sp, #16]
    ldp x9, x10, [sp], #32
    eret
fault:
    ldp x11, x12, [sp, #16]
    ldp x9, x10, [sp], #32
    hvc #1

    .ltorg

start:
    isb
    eret

    .balign 8
pid:
    .quad 1
