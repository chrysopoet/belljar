// The start-time guest of belljar spike 3 (ADR 0006): a static aarch64 Linux program that does nothing
// but exit_group, so a run measures the start of the world and its teardown, as `true` does for gvx and
// for ampoule's microVM.
#define NR_EXIT_GROUP 94

void _start(void) {
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long x0 __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(x0) : "memory");
    for (;;) {}
}
