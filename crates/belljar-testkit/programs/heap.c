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

/* The free memory sysinfo reports, in bytes. */
static u64 free_ram(void) {
    u64 info[14];
    for (int i = 0; i < 14; i++) info[i] = 0;
    if (sc(179, (i64)info, 0, 0, 0, 0, 0) != 0) return 0;
    return info[5];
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

    /* A fixed mapping over whole written blocks reads as zero, and gives the blocks back to the
       pool before anything touches them again (ADR 0080). */
    u64 big = 8UL << 20;
    unsigned char *w = (unsigned char *)xmmap(big, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    check("an 8 MiB mapping gives an address", (i64)w > 0);
    for (u64 i = 0; i < big; i += 4096) w[i] = 0x5A;
    u64 before = free_ram();
    i64 again = sc(SYS_mmap, (i64)w, (i64)big, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | 0x10, -1, 0);
    check("a fixed mapping over it gives the same address", again == (i64)w);
    u64 after = free_ram();
    check("its whole blocks go back to the pool", after >= before + (6UL << 20));
    check("and it reads as zero", all_zero(w, big));

    put("failed: ");
    put_u64(failed);
    put("\n");
    xexit(failed);
}
