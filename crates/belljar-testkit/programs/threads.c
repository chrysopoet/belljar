/* Threads in a world (ADR 0030): raw `clone` with the flags glibc's pthread_create passes, joined
   through the cleared ID word and the futex, as a C library does. The first argument is the case:

     sum N K      N threads each make K calls the sentry answers and add 1 to a shared counter K
                  times; prints {"threads","sum","distinct","ticks","frequency"}
     pingpong M   two threads hand a futex word back and forth M times; prints
                  {"round_trips","ticks","frequency"}
     create M     starts and joins a thread that does nothing, M times; prints
                  {"creates","ticks","frequency"}
     calls K      K calls with one thread, then K with a second thread alive and waiting; prints
                  {"one","two","calls","frequency"}
     many         starts threads until `clone` refuses; prints {"started","refused"}
     group        a thread ends the world with status 7 while the first waits on a futex
     busy         a thread ends the world with status 9 while the first runs without a call
     fault        a thread faults while the first waits
     last         the first thread ends with `exit`; the second writes "child" after a sleep and
                  ends with `exit` too, status 4: the last thread's end is the world's
     sleep NS     sleeps NS nanoseconds; prints {"slept_ticks","frequency"}

   The exit status is 0, or the number of the check that failed. */
#include "sys.h"

#define SYS_exit 93
#define SYS_futex 98
#define SYS_nanosleep 101
#define SYS_gettid 178
#define SYS_clone 220
#define FUTEX_WAIT 0
#define FUTEX_WAKE 1
#define FUTEX_PRIVATE 128
#define CLONE_GLIBC 0x3d0f00UL
#define MAX 64
#define STACK (64 << 10)

static char stacks[MAX][STACK] __attribute__((aligned(16)));

struct thread {
    volatile int tid; /* set by CLONE_PARENT_SETTID, cleared at the thread's end */
    volatile int seen; /* the thread's own gettid */
    u64 arg;
};
static struct thread threads[MAX];

static i64 futex(volatile int *w, i64 op, i64 val) { return sc(SYS_futex, (i64)w, op | FUTEX_PRIVATE, val, 0, 0, 0); }

/* Starts fn(t) on the stack of slot i; gives clone's answer. */
static i64 spawn(int i, void (*fn)(struct thread *)) {
    struct thread *t = &threads[i];
    register i64 x8 __asm__("x8") = SYS_clone;
    register i64 x0 __asm__("x0") = (i64)CLONE_GLIBC;
    register i64 x1 __asm__("x1") = (i64)(stacks[i] + STACK);
    register i64 x2 __asm__("x2") = (i64)&t->tid;
    register i64 x3 __asm__("x3") = 0;
    register i64 x4 __asm__("x4") = (i64)&t->tid;
    register i64 x10 __asm__("x10") = (i64)fn;
    register i64 x11 __asm__("x11") = (i64)t;
    __asm__ volatile(
        "svc #0\n"
        "cbnz x0, 1f\n"
        "mov x0, x11\n"
        "blr x10\n"
        "mov x0, #0\n"
        "mov x8, #93\n"
        "svc #0\n"
        "brk #1\n"
        "1:\n"
        : "+r"(x0)
        : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x10), "r"(x11)
        : "memory", "x30");
    return x0;
}

/* Waits for slot i's thread to end, as pthread_join does. */
static void join(int i) {
    int v;
    while ((v = threads[i].tid) != 0) futex(&threads[i].tid, FUTEX_WAIT, v);
}

static u64 parse(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static int fields;
static void field(const char *name, i64 v) {
    put(fields++ ? ",\"" : "{\"");
    put(name);
    put("\":");
    if (v < 0) { put("-"); v = -v; }
    put_u64((u64)v);
}
static void done(void) { put("}\n"); }

static volatile u64 counter;
static u64 per_thread;
static void add(struct thread *t) {
    t->seen = (int)sc(SYS_gettid, 0, 0, 0, 0, 0, 0);
    for (u64 k = 0; k < per_thread; k++) {
        sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
        __atomic_fetch_add(&counter, 1, __ATOMIC_SEQ_CST);
    }
}

static volatile int ball;
static u64 rounds;
static void partner(struct thread *t) {
    (void)t;
    for (u64 r = 0; r < rounds; r++) {
        while (ball == 0) futex(&ball, FUTEX_WAIT, 0);
        ball = 0;
        futex(&ball, FUTEX_WAKE, 1);
    }
}

static void nothing(struct thread *t) { (void)t; }

static volatile int gate;
static void wait_gate(struct thread *t) {
    (void)t;
    while (gate == 0) futex(&gate, FUTEX_WAIT, 0);
}

static void end_world(struct thread *t) { xexit((int)t->arg); }

static void bad(struct thread *t) {
    (void)t;
    *(volatile int *)0x100000000UL = 1;
}

static void late_child(struct thread *t) {
    (void)t;
    i64 ts[2] = {0, 20 * 1000 * 1000};
    sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    put("child\n");
    sc(SYS_exit, 4, 0, 0, 0, 0, 0);
}

static int is(const char *a, const char *b) {
    while (*a && *a == *b) { a++; b++; }
    return *a == *b;
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(100);
    const char *what = argv[1];
    u64 n = argc > 2 ? parse(argv[2]) : 0, k = argc > 3 ? parse(argv[3]) : 0;
    u64 f = guest_ticks_per_second();
    if (is(what, "sum")) {
        if (n == 0 || n >= MAX) xexit(101);
        per_thread = k;
        u64 t0 = guest_ticks();
        for (u64 i = 1; i <= n; i++) if (spawn((int)i, add) <= 0) xexit(1);
        for (u64 i = 1; i <= n; i++) join((int)i);
        u64 t1 = guest_ticks();
        int distinct = 1;
        for (u64 i = 1; i <= n; i++) {
            if (threads[i].seen <= 1) distinct = 0;
            for (u64 j = 1; j < i; j++) if (threads[i].seen == threads[j].seen) distinct = 0;
        }
        field("threads", (i64)n); field("sum", (i64)counter); field("distinct", distinct);
        field("ticks", (i64)(t1 - t0)); field("frequency", (i64)f); done();
    } else if (is(what, "pingpong")) {
        rounds = n;
        if (spawn(1, partner) <= 0) xexit(1);
        u64 t0 = guest_ticks();
        for (u64 r = 0; r < rounds; r++) {
            ball = 1;
            futex(&ball, FUTEX_WAKE, 1);
            while (ball == 1) futex(&ball, FUTEX_WAIT, 1);
        }
        u64 t1 = guest_ticks();
        join(1);
        field("round_trips", (i64)n); field("ticks", (i64)(t1 - t0)); field("frequency", (i64)f); done();
    } else if (is(what, "create")) {
        u64 t0 = guest_ticks();
        for (u64 r = 0; r < n; r++) {
            if (spawn(1, nothing) <= 0) xexit(1);
            join(1);
        }
        u64 t1 = guest_ticks();
        field("creates", (i64)n); field("ticks", (i64)(t1 - t0)); field("frequency", (i64)f); done();
    } else if (is(what, "calls")) {
        u64 t0 = guest_ticks();
        for (u64 i = 0; i < n; i++) sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
        u64 one = guest_ticks() - t0;
        gate = 0;
        if (spawn(1, wait_gate) <= 0) xexit(1);
        t0 = guest_ticks();
        for (u64 i = 0; i < n; i++) sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
        u64 two = guest_ticks() - t0;
        gate = 1;
        futex(&gate, FUTEX_WAKE, 1);
        join(1);
        field("one", (i64)one); field("two", (i64)two); field("calls", (i64)n); field("frequency", (i64)f); done();
    } else if (is(what, "many")) {
        gate = 0;
        int started = 0;
        i64 refused = 0;
        for (int i = 1; i < MAX; i++) {
            i64 r = spawn(i, wait_gate);
            if (r <= 0) { refused = r; break; }
            started++;
        }
        /* Every slot of the world is taken: one more is refused. */
        if (refused == 0) refused = spawn(0, wait_gate);
        gate = 1;
        futex(&gate, FUTEX_WAKE, 0x7fffffff);
        for (int i = 1; i <= started; i++) join(i);
        field("started", started); field("refused", refused); done();
    } else if (is(what, "group")) {
        threads[1].arg = 7;
        gate = 0;
        if (spawn(1, end_world) <= 0) xexit(1);
        for (;;) futex(&gate, FUTEX_WAIT, 0);
    } else if (is(what, "busy")) {
        threads[1].arg = 9;
        if (spawn(1, end_world) <= 0) xexit(1);
        for (;;) __asm__ volatile("" ::: "memory");
    } else if (is(what, "fault")) {
        gate = 0;
        if (spawn(1, bad) <= 0) xexit(1);
        for (;;) futex(&gate, FUTEX_WAIT, 0);
    } else if (is(what, "last")) {
        if (spawn(1, late_child) <= 0) xexit(1);
        sc(SYS_exit, 3, 0, 0, 0, 0, 0);
        xexit(2);
    } else if (is(what, "sleep")) {
        i64 ts[2] = {(i64)(n / 1000000000UL), (i64)(n % 1000000000UL)};
        u64 t0 = guest_ticks();
        if (sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0) != 0) xexit(1);
        field("slept_ticks", (i64)(guest_ticks() - t0)); field("frequency", (i64)f); done();
    } else {
        xexit(102);
    }
}
