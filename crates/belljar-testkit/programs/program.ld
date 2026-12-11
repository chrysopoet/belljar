/* A test program's place in the guest: its segments at the program's base, which the sentry maps.
   Each segment starts on a page of its own, up to 64 KiB pages, as a linker's default layout does:
   Linux maps a later segment over a page it shares with an earlier one, so code that shared a page
   with read-only data would lose its execute right there (ADR 0066). */
ENTRY(_start)
SECTIONS
{
    . = 0x40200000;
    .text : { *(.text*) }
    . = ALIGN(0x10000);
    .rodata : { *(.rodata*) }
    . = ALIGN(0x10000);
    .data : { *(.data*) }
    .bss : { *(.bss*) *(COMMON) }
}
