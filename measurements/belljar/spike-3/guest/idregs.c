// The program of belljar spike 3 (belljar ADR 0006, step 3 of ADR 0001): a static aarch64 Linux program with no libc.
// It asks the sentry for its six ID registers (system calls 0x1000 + n, read at EL1) and writes them as
// text lines, one `name 0x<hex>` a line, then exits. The host compares them with what it set.

#define NR_WRITE 64
#define NR_EXIT_GROUP 94
#define NR_ID_BASE 0x1000

static inline long sys_id(long n) {
    register long x8 __asm__("x8") = NR_ID_BASE + n;
    register long x0 __asm__("x0");
    __asm__ volatile("svc #0" : "=r"(x0) : "r"(x8) : "memory");
    return x0;
}

static inline long sys3(long nr, long a, long b, long c) {
    register long x8 __asm__("x8") = nr;
    register long x0 __asm__("x0") = a;
    register long x1 __asm__("x1") = b;
    register long x2 __asm__("x2") = c;
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2) : "memory");
    return x0;
}

static char out[256];
static int len;

static void put(const char *s) {
    while (*s) out[len++] = *s++;
}

static void hex(unsigned long v) {
    char d[16];
    int n = 0;
    do { unsigned long digit = v & 0xf; d[n++] = (char)(digit < 10 ? '0' + digit : 'a' + digit - 10); v >>= 4; } while (v);
    put("0x");
    while (n) out[len++] = d[--n];
}

static void line(const char *name, long value) {
    put(name);
    put(" ");
    hex((unsigned long)value);
    put("\n");
}

void _start(void) {
    line("pfr0", sys_id(0));
    line("pfr1", sys_id(1));
    line("isar0", sys_id(2));
    line("isar1", sys_id(3));
    line("mmfr0", sys_id(4));
    line("mmfr1", sys_id(5));
    sys3(NR_WRITE, 1, (long)out, len);
    sys3(NR_EXIT_GROUP, 0, 0, 0);
    for (;;) {}
}
