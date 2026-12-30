// The touch probe of belljar spike 3 (ADR 0006, open question 1): what a first write to new guest memory
// costs under each stage-2 granule. The host maps 64 MiB of fresh memory at BIG_IPA (src/lib.rs) and starts
// the program with the stride in x0; the program writes one byte every stride bytes, then exits. The host
// times the run.
#define NR_EXIT_GROUP 94
#define BIG 0x80000000UL
#define BIG_SIZE (64UL << 20)

void _start(unsigned long stride) {
    for (unsigned long at = 0; at < BIG_SIZE; at += stride) {
        *(volatile unsigned char *)(BIG + at) = 1;
    }
    register long x8 __asm__("x8") = NR_EXIT_GROUP;
    register long x0 __asm__("x0") = 0;
    __asm__ volatile("svc #0" : : "r"(x8), "r"(x0) : "memory");
    for (;;) {}
}
