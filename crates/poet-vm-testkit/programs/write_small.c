/* Writes 56 MiB of its own memory in 4 KiB calls, so the host serves 14,336 boundary writes (ADR
   0020's cost of the remap on a small write). The exit status is 0. */
#include "sys.h"

#define SIZE (56UL << 20)
#define CHUNK 4096UL

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    unsigned char *p = (unsigned char *)xmmap(SIZE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)p <= 0) xexit(1);
    for (u64 i = 0; i < SIZE; i += 4096) p[i] = 1;
    for (u64 i = 0; i < SIZE; i += CHUNK) xwrite(1, p + i, CHUNK);
}
