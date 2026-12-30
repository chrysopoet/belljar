// The streaming-state check of belljar spike 3 (ADR 0006, the SVE question): does streaming SVE mode, and
// what a Z register holds in it, survive a call that the host answers? The guest enters streaming mode,
// fills Z0 with 0x5a, makes N getppid calls (each goes from the sentry to the host with `hvc`, so the vCPU
// leaves and re-enters the guest), then reads SVCR and stores Z0, leaves streaming mode and checks.
// Exit status: 0 both kept, 1 streaming mode lost (SVCR.SM clear), 2 Z0 changed.
    .arch armv9.2-a+sme
    .text
    .global _start
_start:
    smstart sm
    dup z0.b, #0x5a
    mov x20, #1000              // calls to the host
1:  mov x8, #173                // getppid: forwarded to the host
    svc #0
    subs x20, x20, #1
    b.ne 1b
    mrs x19, svcr
    adr x1, buf
    str z0, [x1]
    smstop sm
    tbz x19, #0, lost_sm
    rdsvl x3, #1                // the streaming vector length in bytes
    adr x1, buf
2:  ldrb w4, [x1], #1
    cmp w4, #0x5a
    b.ne lost_z
    subs x3, x3, #1
    b.ne 2b
    mov x0, #0
    b out
lost_sm:
    mov x0, #1
    b out
lost_z:
    mov x0, #2
out:
    mov x8, #94                 // exit_group
    svc #0
3:  b 3b

    .bss
    .balign 16
buf:
    .space 256
