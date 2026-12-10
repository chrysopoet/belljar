/* Allocates and frees a 16 MiB mapping, then keeps the world running for 400 ms, so a block free
   for the hold time can go back to the host (ADR 0010). The host samples the footprint meanwhile. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    u64 len = 16u << 20;
    unsigned char *p = (unsigned char *)xmmap(len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)p < 0) xexit(1);
    for (u64 i = 0; i < len; i += 4096) p[i] = 1;
    if (xmunmap(p, len) != 0) xexit(2);
    /* The spin lasts argv[1] milliseconds (default 400). */
    u64 ms = 400;
    if (argc > 1) { ms = 0; for (const char *c = argv[1]; *c >= '0' && *c <= '9'; c++) ms = ms * 10 + (u64)(*c - '0'); }
    u64 hold_until = guest_ticks() + guest_ticks_per_second() * ms / 1000;
    while (guest_ticks() < hold_until) xbrk(0); /* a call the sentry answers: its give-back check runs after it */
    /* After the give-back, a new mapping reads as zero: every page, before anything is written. */
    unsigned char *q = (unsigned char *)xmmap(len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)q < 0) xexit(3);
    int nonzero = 0;
    for (u64 i = 0; i < len; i += 4096) if (q[i] || q[i + 4095]) nonzero++;
    xexit(nonzero ? 4 : 0);
}
