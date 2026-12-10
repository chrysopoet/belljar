/* Fills the SIMD registers v0 to v31 with a pattern, makes system calls the sentry answers, and
 * checks every register still holds its pattern: a system call keeps the program's SIMD state, as
 * Linux does. Ends with status 0 when all are kept, or 10 when one changed. */
#include "sys.h"

/* simd_fill(seed) puts seed+i in both halves of vi; simd_check(seed) gives 32 when every vi
 * still holds it, or 0. Written in assembly: the C here is built with general registers only. */
__asm__(
    ".arch armv8-a+simd\n"
    ".global simd_fill\nsimd_fill:\n"
    "  mov x1, x0\n"
    ".irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n"
    "  add x2, x1, #\\i\n  mov v\\i\\().d[0], x2\n  mov v\\i\\().d[1], x2\n"
    ".endr\n"
    "  ret\n"
    ".global simd_check\nsimd_check:\n"
    "  mov x1, x0\n"
    ".irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n"
    "  add x2, x1, #\\i\n  mov x3, v\\i\\().d[0]\n  mov x4, v\\i\\().d[1]\n"
    "  cmp x3, x2\n  b.ne 1f\n  cmp x4, x2\n  b.ne 1f\n"
    ".endr\n"
    "  mov x0, #32\n  ret\n"
    "1:\n  mov x0, #0\n"
    "  ret\n");
i64 simd_fill(u64 seed);
i64 simd_check(u64 seed);

static char buf[64];

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    const u64 seed = 0x5a5a000000000100ul;
    simd_fill(seed);
    i64 fd = xopen(AT_FDCWD, "README.md", O_RDONLY);
    if (fd >= 0) {
        xread(fd, buf, sizeof buf);
        xclose(fd);
    }
    xclose(1000);
    i64 kept = simd_check(seed);
    if (kept != 32) xexit(10);
    put("simd kept\n");
}
