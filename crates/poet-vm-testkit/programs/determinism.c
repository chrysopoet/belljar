/* What a deterministic world fixes (ADR h5d2). `determinism` prints its wall clock and its
   monotonic clock, 16 random bytes, AT_RANDOM's bytes, the CPUs and the memory it is told of;
   then starts four threads that each write three lines, sleep a time of their own between them,
   and add to a counter they share without a lock; then joins them and prints the clocks and the
   counter. `determinism counter` reads the counter register itself (`mrs cntvct_el0`). */
#include "clone.h"

#define SYS_sched_getaffinity 123
#define SYS_clock_gettime 113
#define SYS_sysinfo 179
#define SYS_getrandom 278
#define AT_RANDOM 25

static void hex(const unsigned char *b, int n) {
    static const char digits[] = "0123456789abcdef";
    char out[2];
    for (int i = 0; i < n; i++) {
        out[0] = digits[b[i] >> 4];
        out[1] = digits[b[i] & 15];
        xwrite(1, out, 2);
    }
}

static void clocks(const char *label) {
    i64 ts[2];
    put(label);
    sc(SYS_clock_gettime, 0, (i64)ts, 0, 0, 0, 0);
    put(" realtime=");
    put_u64((u64)ts[0]);
    put(".");
    put_u64((u64)ts[1]);
    sc(SYS_clock_gettime, 1, (i64)ts, 0, 0, 0, 0);
    put(" monotonic=");
    put_u64((u64)ts[0]);
    put(".");
    put_u64((u64)ts[1]);
    put("\n");
}

static volatile u64 shared;

static void worker(struct thread *t) {
    int i = (int)t->arg;
    for (int j = 0; j < 3; j++) {
        /* A read, some work, then a write: in parallel, two threads lose each other's adds. */
        u64 v = shared;
        for (volatile int k = 0; k < 20000; k++) {}
        shared = v + 1;
        put("thread ");
        put_u64((u64)i);
        put(" line ");
        put_u64((u64)j);
        put("\n");
        i64 ts[2] = {0, (i64)(5 - i) * 1000000};
        sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    }
}

static void release_spinner(struct thread *t) {
    (void)t;
    shared = 1;
}

void c_main(i64 argc, char **argv) {
    if (argc > 1 && argv[1][0] == 's') {
        if (spawn(1, release_spinner) < 0) xexit(91);
        u64 turns = 0;
        while (!shared) turns++;
        join(1);
        put("spin=");
        put_u64(turns);
        put("\n");
        xexit(0);
    }
    if (argc > 1 && argv[1][0] == 'c') {
        u64 v;
        __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v));
        put("counter=");
        put_u64(v);
        put("\n");
        xexit(0);
    }
    clocks("start");
    unsigned char bytes[16];
    if (sc(SYS_getrandom, (i64)bytes, 16, 0, 0, 0, 0) != 16) xexit(2);
    put("random=");
    hex(bytes, 16);
    put("\n");
    char **p = argv + argc + 1;
    while (*p) p++;
    for (u64 *aux = (u64 *)(p + 1); aux[0] != 0; aux += 2) {
        if (aux[0] == AT_RANDOM) {
            put("at_random=");
            hex((const unsigned char *)aux[1], 16);
            put("\n");
        }
    }
    u64 mask[16] = {0};
    i64 n = sc(SYS_sched_getaffinity, 0, sizeof mask, (i64)mask, 0, 0, 0);
    u64 cpus = 0;
    for (i64 i = 0; i < n / 8; i++)
        for (u64 m = mask[i]; m; m &= m - 1) cpus++;
    put("cpus=");
    put_u64(cpus);
    put("\n");
    u64 info[16] = {0};
    sc(SYS_sysinfo, (i64)info, 0, 0, 0, 0, 0);
    put("totalram=");
    put_u64(info[4]);
    put("\n");
    for (int i = 1; i <= 4; i++) {
        threads[i].arg = (u64)i;
        if (spawn(i, worker) <= 0) xexit(3);
    }
    for (int i = 1; i <= 4; i++) join(i);
    put("counter=");
    put_u64(shared);
    put("\n");
    clocks("end");
    xexit(0);
}
