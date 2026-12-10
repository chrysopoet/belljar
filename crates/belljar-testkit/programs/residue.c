/* Residue of a world (ADR 0013, decision 7). `sc` writes a marker into the stack, the heap and
   the program's data; `pk` counts the non-zero bytes it finds in the same places. A world after
   a `sc` world on the same platform must count zero. The two arguments have the same length, so
   the stack pointer is the same in both. */
#include "sys.h"

static unsigned char marker[4096];
#define STACK_AT (65536)
#define HEAP_AT (65536)

static u64 count_nonzero(const unsigned char *p, u64 n) {
    u64 c = 0;
    for (u64 i = 0; i < n; i++) c += p[i] != 0;
    return c;
}

void c_main(i64 argc, char **argv) {
    (void)argc;
    char *mode = argv[1];
    u64 sp_here;
    __asm__ volatile("mov %0, sp" : "=r"(sp_here));
    unsigned char *stack_at = (unsigned char *)(sp_here - STACK_AT);
    u64 heap = (u64)xbrk(0);
    if (mode[0] == 's') {
        for (u64 i = 0; i < 4096; i++) { stack_at[i] = 0xAB; marker[i] = 0xAB; }
        if ((u64)xbrk(heap + HEAP_AT) != heap + HEAP_AT) xexit(3);
        for (u64 i = 0; i < 4096; i++) ((unsigned char *)heap)[i] = 0xAB;
        put("scribbled\n");
        xexit(0);
    }
    /* The break is grown before it is read: memory past it is not mapped (ADR 0029). */
    if ((u64)xbrk(heap + HEAP_AT) != heap + HEAP_AT) xexit(3);
    u64 n = count_nonzero(stack_at, 4096) + count_nonzero((unsigned char *)heap, 4096) +
            count_nonzero(marker, 4096);
    put_u64(n);
    put("\n");
    xexit(0);
}
