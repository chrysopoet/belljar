/* The sentry's block: the vector table first, at the base the host maps the sentry at. */
ENTRY(start)
SECTIONS
{
    . = 0x40000000;
    .text : { KEEP(*(.text.vectors)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) }
    .data : { *(.data .data.*) }
    .bss (NOLOAD) : { *(.bss .bss.*) *(COMMON) }
    /* The statics end below the control block (0x40100000), which the host writes. */
    ASSERT(. <= 0x40100000, "belljar-sentry: the statics overlap the control block")
    /DISCARD/ : { *(.eh_frame*) *(.note*) }
}
