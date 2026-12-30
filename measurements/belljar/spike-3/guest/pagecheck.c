// The page check of belljar spike 3 (ADR 0006, open question 1): the host maps one 4 KiB page at a 4 KiB
// boundary that is not a 16 KiB one (EXTRA_IPA in src/lib.rs) and writes MAGIC at its start. The guest
// reads it, writes it back plus one at byte 8, and exits 0 if it read MAGIC, 1 if not. A page the
// hypervisor did not map faults at the read.
#define NR_EXIT_GROUP 94
#define EXTRA 0x40401000UL
#define MAGIC 0xb311a70000000006UL

void _start(void) {
    volatile unsigned long *page = (volatile unsigned long *)EXTRA;
    unsigned long seen = page[0];
    page[1] = seen + 1;
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long x0 __asm__("x0") = seen == MAGIC ? 0 : 1;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(x0) : "memory");
    for (;;) {}
}
