// The SME check of belljar spike 3 (ADR 0006, the EL2 question): one plain SME instruction, RDSVL x0, #1,
// encoded directly. It exits 0 if it runs; the sentry reports a fault if not. Compare with svecheck.c.
#define NR_EXIT_GROUP 94

void _start(void) {
    register long x0 __asm__("x0");
    __asm__ volatile(".inst 0x04bf5820" : "=r"(x0));  // RDSVL x0, #1
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long status __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(status) : "memory");
    for (;;) {}
}
