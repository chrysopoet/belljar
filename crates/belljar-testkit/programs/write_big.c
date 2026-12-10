/* Maps 56 MiB, touches every page, and writes it in one call, so the host reads all of it at a
   boundary crossing (ADR 0019). The exit status is 0. */
#include "sys.h"

#define SIZE (56UL << 20)

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    unsigned char *p = (unsigned char *)xmmap(SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)p <= 0) xexit(1);
    for (u64 i = 0; i < SIZE; i += 4096) p[i] = 1;
    xwrite(1, p, SIZE);
}
