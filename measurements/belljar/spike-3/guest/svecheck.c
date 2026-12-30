// The SVE check of belljar spike 3 (ADR 0006, open question 2): one SVE instruction, RDVL x0, #1, encoded
// directly so no compiler flag is needed. Whether it runs depends on the hardware, not on the ID register,
// so the guest reports what happens: it exits 0 if the instruction ran, and the sentry reports a fault if not.
#define NR_EXIT_GROUP 94

void _start(void) {
    register long x0 __asm__("x0");
    __asm__ volatile(".inst 0x04bf5020" : "=r"(x0));  // RDVL x0, #1
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long status __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(status) : "memory");
    for (;;) {}
}
