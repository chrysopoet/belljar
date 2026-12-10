/* A test program's place in the guest: its segments at the program's base, which the sentry maps. */
ENTRY(_start)
SECTIONS
{
    . = 0x40200000;
    .text : { *(.text*) }
    .rodata : { *(.rodata*) }
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
}
