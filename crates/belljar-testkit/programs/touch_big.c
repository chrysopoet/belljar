/* Memory backed on first touch (ADR 0029): `touch_big MIB` maps MIB MiB, writes one byte in each
   4 KiB page, and prints the ticks of the touch as JSON; then it unmaps it, maps it again, and
   checks that the pages read as zero. `touch_big MIB u` instead reads an address nothing maps,
   which must end the run as the program's fault. The exit status is 0, or the check that failed. */
#include "sys.h"

static u64 parse(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(10);
    u64 size = parse(argv[1]) << 20;
    if (argc > 2 && argv[2][0] == 'u') {
        volatile unsigned char *nothing = (volatile unsigned char *)0x100000000UL;
        xexit(*nothing + 11);
    }
    unsigned char *p = (unsigned char *)xmmap(size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)p <= 0) xexit(1);
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < size; i += 4096) p[i] = 1;
    u64 t1 = guest_ticks();
    for (u64 i = 0; i < size; i += 4096) if (p[i] != 1) xexit(2);
    if (xmunmap(p, size) != 0) xexit(3);
    unsigned char *q = (unsigned char *)xmmap(size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (q != p) xexit(4);
    for (u64 i = 0; i < size; i += 4096) if (q[i] != 0) xexit(5);
    put("{\"touch_ticks\":");
    put_u64(t1 - t0);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put(",\"mib\":");
    put_u64(size >> 20);
    put("}\n");
    xexit(0);
}
