/* A test program's place in the guest: its segments at 0x400000, the address a non-position-independent program is linked at (ADR 0045). */
ENTRY(_start)
SECTIONS
{
    . = 0x00400000;
    .text : { *(.text*) }
    .rodata : { *(.rodata*) }
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
}
