// The program of belljar spike 1 (belljar ADR 0002): a static aarch64 Linux program with no libc.
// It times 1,000,000 getpid calls (the sentry answers them) and 100,000 getppid calls (the host
// answers them), writes its results as JSON to standard output and exits.

#define NR_WRITE 64
#define NR_EXIT_GROUP 94
#define NR_GETPID 172
#define NR_GETPPID 173

#define GETPID_CALLS 1000000
#define GETPPID_CALLS 100000

static inline long sys0(long nr) {
    register long x8 __asm__("x8") = nr;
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

static inline unsigned long ticks(void) {
    unsigned long v;
    __asm__ volatile("isb; mrs %0, cntvct_el0" : "=r"(v));
    return v;
}

static inline unsigned long frequency(void) {
    unsigned long v;
    __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(v));
    return v;
}

static char out[256];
static int len;

static void put(const char *s) {
    while (*s) out[len++] = *s++;
}

static void num(unsigned long v) {
    char d[24];
    int n = 0;
    do { d[n++] = (char)('0' + v % 10); v /= 10; } while (v);
    while (n) out[len++] = d[--n];
}

void _start(void) {
    long sum = 0;
    unsigned long t0 = ticks();
    for (int i = 0; i < GETPID_CALLS; i++) sum += sys0(NR_GETPID);
    unsigned long t1 = ticks();
    for (int i = 0; i < GETPPID_CALLS; i++) sum += sys0(NR_GETPPID);
    unsigned long t2 = ticks();

    put("{\"getpid_calls\": "); num(GETPID_CALLS);
    put(", \"getpid_ticks\": "); num(t1 - t0);
    put(", \"getppid_calls\": "); num(GETPPID_CALLS);
    put(", \"getppid_ticks\": "); num(t2 - t1);
    put(", \"frequency\": "); num(frequency());
    put(", \"sum\": "); num((unsigned long)sum);
    put("}\n");
    sys3(NR_WRITE, 1, (long)out, len);
    sys3(NR_EXIT_GROUP, 0, 0, 0);
    for (;;) {}
}
