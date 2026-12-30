/* Threads for the test programs: raw `clone` with the flags glibc's pthread_create
   passes, joined through the cleared ID word and the futex, as a C library does. */
#ifndef BELLJAR_CLONE_H
#define BELLJAR_CLONE_H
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
static __attribute__((unused)) i64 spawn(int i, void (*fn)(struct thread *)) {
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
static __attribute__((unused)) void join(int i) {
    int v;
    while ((v = threads[i].tid) != 0) futex(&threads[i].tid, FUTEX_WAIT, v);
}

#endif
