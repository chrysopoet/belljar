/* A test program's place in the guest: its segments at 0x10000, the lowest address a program may be linked at, where Go links its programs. */
ENTRY(_start)
SECTIONS
{
    . = 0x00010000;
    .text : { *(.text*) }
    .rodata : { *(.rodata*) }
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
}
