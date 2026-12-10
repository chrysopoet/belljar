/* A loop of allocating and freeing 56 MiB, n times, touching each page. The arena of a world is 58 MiB
   (ADR 0010), so 56 MiB is the largest loop that fits. Argument: n. */
#include "sys.h"

static u64 parse(const char *s) { u64 v = 0; while (*s >= '0' && *s <= '9') v = v * 10 + (u64)(*s++ - '0'); return v; }

void c_main(i64 argc, char **argv) {
    u64 n = argc > 1 ? parse(argv[1]) : 1;
    u64 len = 56u << 20;
    /* With a second argument "fill", the loop only zeroes one mapping n times, with no call: the
       floor of the zeroing that a mapping costs. */
    if (argc > 2) {
        unsigned char *p = (unsigned char *)xmmap(len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if ((i64)p < 0) xexit(1);
        for (u64 k = 0; k < n; k++) for (u64 i = 0; i < len; i++) p[i] = 0;
        xexit(0);
    }
    for (u64 k = 0; k < n; k++) {
        unsigned char *p = (unsigned char *)xmmap(len, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if ((i64)p < 0) xexit(1);
        for (u64 i = 0; i < len; i += 4096) p[i] = 1;
        if (xmunmap(p, len) != 0) xexit(2);
    }
    xexit(0);
}
