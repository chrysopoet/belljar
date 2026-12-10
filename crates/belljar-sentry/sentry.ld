/* The sentry's block: the vector table first, at the base the host maps the sentry at. */
ENTRY(start)
SECTIONS
{
    . = 0x40000000;
    .text : { KEEP(*(.text.vectors)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) }
    /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
