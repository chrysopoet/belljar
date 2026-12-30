// The streaming check of belljar spike 3 (ADR 0006, the EL2 question): RDVL run inside streaming SVE mode.
// SMSTART (SVCR.SM set), then RDVL x0, #1, then SMSTOP, then exit. If the host has no SVE, the SVE instruction
// is legal only in streaming mode, where SME allows it. Encoded directly.
#define NR_EXIT_GROUP 94

void _start(void) {
    __asm__ volatile(".inst 0xd503437f");  // SMSTART
    register long x0 __asm__("x0");
    __asm__ volatile(".inst 0x04bf5020" : "=r"(x0));  // RDVL x0, #1
    __asm__ volatile(".inst 0xd503447f");  // SMSTOP
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long status __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(status) : "memory");
    for (;;) {}
}
