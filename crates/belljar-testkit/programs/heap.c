/* Memory calls of the sentry (ADR 0010): each check prints its name and whether it held. The exit
   status is the number of checks that failed. */
#include "sys.h"

static int failed;
static void check(const char *name, int held) {
    put(name);
    put(held ? ": ok\n" : ": FAILED\n");
    if (!held) failed++;
}

static int all_zero(const unsigned char *p, u64 n) {
    for (u64 i = 0; i < n; i++) if (p[i]) return 0;
    return 1;
}

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    /* A mapping is zero, and a page written and freed is zero when it is handed out again. */
    unsigned char *a = (unsigned char *)xmmap(8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    check("mmap returns an address", (i64)a > 0);
    check("a new mapping reads as zero", a && all_zero(a, 8192));
    if (a) for (u64 i = 0; i < 8192; i++) a[i] = 0xAB;
    check("a mapping keeps what is written", a && a[4097] == 0xAB);
    check("munmap frees the range", xmunmap(a, 8192) == 0);
    unsigned char *b = (unsigned char *)xmmap(8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    check("the freed range is handed out again", b == a);
    check("and reads as zero", b && all_zero(b, 8192));

    /* madvise zeroes in place and keeps the mapping. */
    if (b) for (u64 i = 0; i < 8192; i++) b[i] = 0x5C;
    check("madvise DONTNEED is accepted", xmadvise(b, 8192, MADV_DONTNEED) == 0);
    check("DONTNEED leaves zero", b && all_zero(b, 8192));
    check("MADV_FREE is accepted", xmadvise(b, 4096, MADV_FREE) == 0);
    check("an unknown advice is EINVAL", xmadvise(b, 4096, 99) == -22);

    /* Every protection is accepted and none is enforced (ADR 0027): the pages stay writable. */
    check("mprotect to read-write is accepted", xmprotect(b, 4096, PROT_READ | PROT_WRITE) == 0);
    check("mprotect to read-only is accepted", xmprotect(b, 4096, PROT_READ) == 0);
    check("mmap with read-only gives an address", xmmap(4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1) > 0);
    check("a protection Linux does not have is EINVAL", xmprotect(b, 4096, 8) == -22);

    /* A file mapping needs an open file (ADR 0026): descriptor 3 is not open. */
    check("a file mapping of a descriptor not open is EBADF", xmmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, 3) == -9);
    check("a zero-length mapping is EINVAL", xmmap(0, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1) == -22);

    /* brk grows zeroed, and a break that cannot be given is kept. */
    u64 start = xbrk(0);
    check("brk reports the break", start != 0);
    u64 grown = xbrk(start + 10000);
    check("brk grows", grown == start + 10000);
    unsigned char *h = (unsigned char *)start;
    check("the grown break reads as zero", all_zero(h, 10000));
    check("a break past the arena is refused", xbrk(0xFFFFFFFFFFFF) == grown);
    check("brk shrinks", xbrk(start) == start);

    put("failed: ");
    put_u64(failed);
    put("\n");
    xexit(failed);
}
