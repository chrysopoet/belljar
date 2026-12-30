// The control of the SVE check (ADR 0006, open question 2): one instruction that is undefined on every
// architecture, so the fault path must report its own exception class, not SVE's. Encoded directly.
#define NR_EXIT_GROUP 94

void _start(void) {
    __asm__ volatile(".inst 0x00000000");  // UDF #0
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long status __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(status) : "memory");
    for (;;) {}
}
