/* A test program's place in the guest: its segments at 0x10000, the lowest address a program may be linked at, where Go links its programs.
   Each segment starts on a page of its own, as in program.ld, so .text, .rodata and .data carry distinct page protections. */
ENTRY(_start)
SECTIONS
{
    . = 0x00010000;
    .text : { *(.text*) }
    . = ALIGN(0x10000);
    .rodata : { *(.rodata*) }
    . = ALIGN(0x10000);
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
}
