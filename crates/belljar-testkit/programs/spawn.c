/* Processes (ADR 0034): `vfork` and `execve` of itself, as glibc's posix_spawn does, then
   `wait4`. argv[0] is its own path in the image. The first argument is the case:

     status N      a child exits with N; prints "child N: pid P ppid 1" from the child, then
                   "reaped N" from the parent
     shared        the child writes the parent's memory before its execve, which the parent sees,
                   and after it writes its own copy of a static, which the parent does not see;
                   prints "shared ok"
     concurrent N  N children run at once, each sleeping 10 ms and exiting with its number; the
                   parent reaps them in any order; prints "concurrent ok N"
     threads       a child starts a thread that spins in the program and one that waits on a
                   futex for ever, then exits with 5; prints "threads ok"
     futex         the parent wakes a word at the address where its child waits on its own word;
                   the child's wait times out; prints "futex ok"
     bench M       M spawns of a child that exits at once, each reaped; prints
                   {"spawn_wait","rounds","frequency"}, ticks for all of them

   A child is the same program with "child …" arguments. The exit status is 0, or the number of
   the check that failed. */
#include "clone.h"

#define SYS_execve 221
#define SYS_wait4 260
#define SYS_getpid 172
#define SYS_getppid 173
#define CLONE_VM 0x100
#define CLONE_VFORK 0x4000
#define SIGCHLD 17
#define FUTEX_WAIT_PRIVATE (FUTEX_WAIT | FUTEX_PRIVATE)
#define EAGAIN 11
#define ETIMEDOUT 110

static char child_stack[STACK] __attribute__((aligned(16)));
static char *self;
static char *env[] = {"FROM=spawn", 0};
static volatile int written;
static volatile int own = 1;

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static char *decimal(u64 n, char *end) {
    *--end = 0;
    do { *--end = (char)('0' + n % 10); n /= 10; } while (n);
    return end;
}

/* clone(CLONE_VM | CLONE_VFORK | SIGCHLD) on the child's stack, and in the child, with no stack
   used, a write of 1 to `*mark` then execve(path, argv, env), or exit_group(127). Gives the
   child's PID, once the child has called execve or ended. */
static i64 vfork_exec(char **argv, volatile int *mark) {
    register i64 x8 __asm__("x8") = SYS_clone;
    register i64 x0 __asm__("x0") = CLONE_VM | CLONE_VFORK | SIGCHLD;
    register i64 x1 __asm__("x1") = (i64)(child_stack + STACK);
    register i64 x2 __asm__("x2") = 0;
    register i64 x3 __asm__("x3") = 0;
    register i64 x4 __asm__("x4") = 0;
    register i64 x10 __asm__("x10") = (i64)argv[0];
    register i64 x11 __asm__("x11") = (i64)argv;
    register i64 x12 __asm__("x12") = (i64)env;
    register i64 x13 __asm__("x13") = (i64)mark;
    __asm__ volatile(
        "svc #0\n"
        "cbnz x0, 1f\n"
        "mov w14, #1\n"
        "str w14, [x13]\n"
        "mov x0, x10\n"
        "mov x1, x11\n"
        "mov x2, x12\n"
        "mov x8, #221\n"
        "svc #0\n"
        "mov x0, #127\n"
        "mov x8, #94\n"
        "svc #0\n"
        "brk #1\n"
        "1:\n"
        : "+r"(x0)
        : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x10), "r"(x11), "r"(x12), "r"(x13)
        : "memory", "x14");
    return x0;
}

/* Starts `self child WORDS…` and gives its PID. */
static i64 start(const char *a, const char *b) {
    char *argv[] = {self, "child", (char *)a, (char *)b, 0};
    static volatile int unused;
    return vfork_exec(argv, &unused);
}

/* Reaps `pid` (-1: any child); gives its exit status, and its PID in *who. */
static int reap(i64 pid, i64 *who) {
    int status = -1;
    i64 r = sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0);
    if (r <= 0) xexit(90);
    if (who) *who = r;
    return (status >> 8) & 0xff;
}

static void spinner(struct thread *t) {
    (void)t;
    for (;;) __asm__ volatile("" ::: "memory");
}

static volatile int never;
static void sleeper(struct thread *t) {
    (void)t;
    for (;;) futex(&never, FUTEX_WAIT, 0);
}

static volatile int word;

/* The child's side of each case. */
static void child(i64 argc, char **argv) {
    if (argc < 3) xexit(80);
    const char *what = argv[2];
    if (same(what, "status")) {
        u64 n = number(argv[3]);
        char buf[24];
        put("child ");
        put(decimal(n, buf + sizeof buf));
        put(": pid ");
        put(decimal((u64)sc(SYS_getpid, 0, 0, 0, 0, 0, 0), buf + sizeof buf));
        put(" ppid ");
        put(decimal((u64)sc(SYS_getppid, 0, 0, 0, 0, 0, 0), buf + sizeof buf));
        put("\n");
        xexit((int)n);
    }
    if (same(what, "own")) {
        /* A space of its own: the static is the program's first value, and a write stays here. */
        if (own != 1) xexit(81);
        own = 99;
        xexit(0);
    }
    if (same(what, "sleep")) {
        struct { i64 s, ns; } ts = {0, 10 * 1000 * 1000};
        sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
        xexit((int)number(argv[3]));
    }
    if (same(what, "threads")) {
        if (spawn(1, spinner) <= 0 || spawn(2, sleeper) <= 0) xexit(82);
        struct { i64 s, ns; } ts = {0, 5 * 1000 * 1000};
        sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
        xexit(5);
    }
    if (same(what, "futex")) {
        struct { i64 s, ns; } ts = {0, 200 * 1000 * 1000};
        i64 r = sc(SYS_futex, (i64)&word, FUTEX_WAIT_PRIVATE, 0, (i64)&ts, 0, 0);
        xexit(r == -ETIMEDOUT ? 0 : 83);
    }
    if (same(what, "exit")) xexit(0);
    xexit(84);
}

void c_main(i64 argc, char **argv) {
    self = argv[0];
    if (argc < 2) xexit(2);
    const char *what = argv[1];
    if (same(what, "child")) child(argc, argv);
    if (same(what, "status") && argc > 2) {
        i64 pid = start("status", argv[2]), who;
        if (pid <= 1) xexit(10);
        int code = reap(pid, &who);
        if (who != pid) xexit(11);
        char buf[24];
        put("reaped ");
        put(decimal((u64)code, buf + sizeof buf));
        put("\n");
    } else if (same(what, "shared")) {
        char *child_argv[] = {self, "child", "own", 0};
        i64 pid = vfork_exec(child_argv, &written);
        if (pid <= 1) xexit(20);
        if (written != 1) xexit(21); /* the child wrote the parent's memory before its execve */
        if (reap(pid, 0) != 0) xexit(22);
        if (own != 1) xexit(23); /* and its later write was to its own space */
        put("shared ok\n");
    } else if (same(what, "concurrent") && argc > 2) {
        u64 n = number(argv[2]);
        if (n == 0 || n > 63) xexit(30);
        char nums[63][4];
        for (u64 i = 0; i < n; i++) {
            if (start("sleep", decimal(i + 1, nums[i] + 4)) <= 1) xexit(31);
        }
        /* 63 children and this process are the 64 a world has (ADR 0064): the next is refused,
           and an ended child that is not reaped yet keeps its place. */
        if (n == 63 && start("sleep", "1") != -EAGAIN) xexit(33);
        u64 seen = 0;
        for (u64 i = 0; i < n; i++) seen |= 1ul << reap(-1, 0);
        /* Each child's status is its number, 1 to n: bits 1 to n. */
        if (seen != (~0ul >> (63 - n)) - 1) xexit(32);
        char buf[24];
        put("concurrent ok ");
        put(decimal(n, buf + sizeof buf));
        put("\n");
    } else if (same(what, "threads")) {
        i64 pid = start("threads", 0);
        if (pid <= 1) xexit(40);
        if (reap(pid, 0) != 5) xexit(41);
        put("threads ok\n");
    } else if (same(what, "futex")) {
        i64 pid = start("futex", 0);
        if (pid <= 1) xexit(50);
        /* While the child waits on `word` in its space, wake the same address in this one. */
        for (int i = 0; i < 2000; i++) futex(&word, FUTEX_WAKE, 1 << 30);
        if (reap(pid, 0) != 0) xexit(51);
        put("futex ok\n");
    } else if (same(what, "bench") && argc > 2) {
        u64 m = number(argv[2]);
        u64 t0 = guest_ticks();
        for (u64 i = 0; i < m; i++) {
            i64 pid = start("exit", 0);
            if (pid <= 1) xexit(60);
            if (reap(pid, 0) != 0) xexit(61);
        }
        u64 ticks = guest_ticks() - t0;
        put("{\"spawn_wait\":");
        put_u64(ticks);
        put(",\"rounds\":");
        put_u64(m);
        put(",\"frequency\":");
        put_u64(guest_ticks_per_second());
        put("}\n");
    } else {
        xexit(3);
    }
}
