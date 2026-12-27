/* Signals: a handler's frame, `rt_sigreturn`, a wait cut short, the default actions.
   argv[0] is its own path in the image. The first argument is the case:

     handler    a signal sent to oneself runs its handler before `tgkill` returns, with the signal,
                a `siginfo` (`SI_TKILL`, the sender's ID) and a `ucontext`; a register the handler
                changes in the context is the one the program has after it, which shows that
                `rt_sigreturn` restores every register; prints "handler ok"
     eintr      a thread blocked in `read` of a pipe, as `cargo`'s jobserver helper is, is cut short
                by `tgkill` of a handler without `SA_RESTART`: the read is `EINTR` after the
                handler ran; prints "eintr ok"
     restart    the same with `SA_RESTART`: the read starts again after the handler and gets the
                byte written later; prints "restart ok"
     spin       a sibling interrupts a loop that makes no calls
     sleep      a `nanosleep` of 30 s is cut short by a thread's signal, and returns `EINTR` in
                under 5 s; prints "sleep ok"
     mask       a blocked signal stays pending, `rt_sigpending` shows it, and its handler runs
                before `rt_sigprocmask` that unblocks it returns; prints "mask ok"
     kill       `kill` ends a child that never calls the sentry, and `SIGTERM` to oneself ends a
                child; `wait4` reports each signal; prints "kill ok"
     pipe       a write with no reader is `EPIPE` when `SIGPIPE` is ignored, and ends a child
                (status 13) when it is not; prints "pipe ok"
     chld       a child's end runs the parent's `SIGCHLD` handler, with the child's ID and status;
                prints "chld ok"
     chldsleep  the same while the parent sleeps: the sleep is cut short and the handler runs;
                prints "chldsleep ok"
     altstack   a handler with `SA_ONSTACK` runs on the alternate stack; prints "altstack ok"
     alarm      a timer (`setitimer`, `ITIMER_REAL`) cuts short a `read` of a pipe, a `nanosleep`
                and a futex wait, each `EINTR` in under 5 s after its handler ran with `SI_KERNEL`;
                `getitimer` reads it back; an interval timer runs its handler again and again;
                prints "alarm ok"
     alarmkill  a timer whose `SIGALRM` is not caught ends a sleeping world with 128 + 14
     timeout    as coreutils' `timeout`: a POSIX timer (`timer_create`, `timer_settime`) signals
                a parent that waits for its sleeping child with `wait4` and `rt_sigsuspend`, with
                `SI_TIMER` and the timer's ID; its handler ends the child with `SIGTERM`; prints
                "timeout ok"
     timerkill  a POSIX timer whose `SIGALRM` is not caught ends a sleeping world with 128 + 14
     bench M    M signals to oneself, each with its handler; prints {"signal","rounds","frequency"}

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_kill 129
#define SYS_tgkill 131
#define SYS_sigaltstack 132
#define SYS_rt_sigsuspend 133
#define SYS_rt_sigaction 134
#define SYS_rt_sigprocmask 135
#define SYS_rt_sigpending 136
#define SYS_getpid 172
#define SYS_pipe2 59
#define SYS_wait4 260
#define SIGKILL 9
#define SIGUSR1 10
#define SIGPIPE 13
#define SIGTERM 15
#define SIGCHLD 17
#define SIGALRM 14
#define SYS_getitimer 102
#define SYS_setitimer 103
#define SYS_timer_create 107
#define SYS_timer_settime 110
#define SYS_timer_delete 111
#define SA_ONSTACK 0x08000000UL
#define SA_RESTART 0x10000000UL
#define SIG_IGN 1UL
#define EINTR 4
#define EPIPE 32

struct sa {
    u64 handler, flags, restorer, mask;
};

/* As glibc on aarch64 does: no `SA_RESTORER`, and 0 for `sa_restorer`. The handler returns into
   code the sentry writes in its frame. */
static i64 sigaction(int sig, u64 handler, u64 flags) {
    struct sa a = {handler, flags, 0, 0};
    return sc(SYS_rt_sigaction, sig, (i64)&a, 0, 8, 0, 0);
}

static i64 block(int sig, int how) {
    u64 set = 1UL << (sig - 1);
    return sc(SYS_rt_sigprocmask, how, (i64)&set, 0, 8, 0, 0);
}

static i64 mypid(void) { return sc(SYS_getpid, 0, 0, 0, 0, 0, 0); }
static i64 mytid(void) { return sc(SYS_gettid, 0, 0, 0, 0, 0, 0); }
static i64 tgkill(i64 pid, i64 tid, int sig) { return sc(SYS_tgkill, pid, tid, sig, 0, 0, 0); }

static volatile int runs;
static volatile int got_sig;
static volatile int got_code;
static volatile int got_pid;
static volatile int got_status;
static volatile u64 handler_sp;

static void handler(int sig, int *info, char *uc) {
    runs++;
    got_sig = sig;
    got_code = info[2];
    got_pid = info[4];
    got_status = info[6];
    /* x20 in the context is what the program has after the handler. */
    *(u64 *)(uc + 176 + 8 + 8 * 20) = 0x1234;
    char here;
    handler_sp = (u64)&here;
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static void pipe2_(int fds[2]) {
    if (sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0) != 0) xexit(92);
}

static i64 fork(void) { return sc(SYS_clone, 17, 0, 0, 0, 0, 0); }

/* Reaps `pid`: its wait status, or -1. */
static int reap(i64 pid) {
    int status = -1;
    if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) return -1;
    return status;
}

static void handler_case(void) {
    if (sigaction(SIGUSR1, (u64)handler, 0) != 0) xexit(10);
    i64 pid = mypid(), tid = mytid();
    i64 r20;
    __asm__ volatile(
        "mov x20, #0x77\n"
        "mov x8, %[nr]\n"
        "mov x0, %[pid]\n"
        "mov x1, %[tid]\n"
        "mov x2, %[sig]\n"
        "svc #0\n"
        "mov %[out], x20\n"
        : [out] "=r"(r20)
        : [nr] "r"((i64)SYS_tgkill), [pid] "r"(pid), [tid] "r"(tid), [sig] "r"((i64)SIGUSR1)
        : "x0", "x1", "x2", "x8", "x20", "memory");
    if (runs != 1) xexit(11);
    if (got_sig != SIGUSR1) xexit(12);
    if (got_code != -6) xexit(13);
    if (got_pid != (int)pid) xexit(14);
    if (r20 != 0x1234) xexit(15);
    put("handler ok\n");
}

static int pipe_fds[2];
static volatile i64 read_result;
static volatile int blocked;

static void reader(struct thread *t) {
    char b;
    blocked = 1;
    read_result = sc(SYS_read, pipe_fds[0], (i64)&b, 1, 0, 0, 0);
    t->seen = 1;
}

static void nap(u64 ms) {
    u64 ts[2] = {ms / 1000, (ms % 1000) * 1000000};
    sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
}

static void eintr_case(u64 flags, int restart) {
    pipe2_(pipe_fds);
    if (sigaction(SIGUSR1, (u64)handler, flags) != 0) xexit(20);
    if (spawn(1, reader) < 0) xexit(21);
    while (!blocked) nap(1);
    nap(50);
    if (tgkill(mypid(), threads[1].tid, SIGUSR1) != 0) xexit(22);
    if (restart) {
        nap(50);
        if (threads[1].seen) xexit(23); /* the read starts again and waits */
        char b = 'x';
        if (sc(SYS_write, pipe_fds[1], (i64)&b, 1, 0, 0, 0) != 1) xexit(24);
    }
    join(1);
    if (runs != 1) xexit(25);
    if (restart ? read_result != 1 : read_result != -EINTR) xexit(26);
    put(restart ? "restart ok\n" : "eintr ok\n");
}

static void signaller(struct thread *t) {
    nap(50);
    tgkill(mypid(), t->arg, SIGUSR1);
}

static void count_signal(int sig) {
    __asm__ volatile(".arch_extension simd\n movi v31.16b, #0\n msr fpsr, xzr");
    if (sig == SIGUSR1) runs++;
}

static void spin_case(void) {
    if (sigaction(SIGUSR1, (u64)count_signal, SA_RESTART) != 0) xexit(35);
    threads[2].arg = (u64)mytid();
    __asm__ volatile(".arch_extension simd\n movi v31.16b, #85\n msr fpsr, %0" :: "r"(1UL));
    if (spawn(2, signaller) < 0) xexit(36);
    u64 limit = guest_ticks() + 5 * guest_ticks_per_second();
    while (!runs) {
        if (guest_ticks() >= limit) xexit(37);
    }
    u64 high, status;
    __asm__ volatile(".arch_extension simd\n umov %0, v31.d[1]\n mrs %1, fpsr" : "=r"(high), "=r"(status));
    if (high != 0x5555555555555555UL || status != 1) xexit(39);
    join(2);
    if (runs != 1) xexit(38);
    put("spin ok\n");
}

static void sleep_case(void) {
    if (sigaction(SIGUSR1, (u64)handler, 0) != 0) xexit(30);
    threads[2].arg = (u64)mytid();
    if (spawn(2, signaller) < 0) xexit(31);
    u64 t0 = guest_ticks();
    u64 ts[2] = {30, 0};
    i64 r = sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    u64 took = (guest_ticks() - t0) / guest_ticks_per_second();
    join(2);
    if (r != -EINTR) xexit(32);
    if (took >= 5) xexit(33);
    if (runs != 1) xexit(34);
    put("sleep ok\n");
}

/* Sets the real-time timer to `value_ms`, then every `every_ms`. */
static i64 alarm_in(u64 value_ms, u64 every_ms) {
    u64 t[4] = {every_ms / 1000, (every_ms % 1000) * 1000, value_ms / 1000, (value_ms % 1000) * 1000};
    return sc(SYS_setitimer, 0, (i64)t, 0, 0, 0, 0);
}

/* Checks a call `r` that the timer cut short, `t0` its start: check numbers from `n`. */
static void cut_short(i64 r, u64 t0, int want_runs, int n) {
    if (r != -EINTR) xexit(n);
    if ((guest_ticks() - t0) / guest_ticks_per_second() >= 5) xexit(n + 1);
    if (runs != want_runs || got_sig != SIGALRM || got_code != 0x80) xexit(n + 2);
}

static void alarm_case(void) {
    if (sigaction(SIGALRM, (u64)handler, 0) != 0) xexit(130);
    /* A read of a pipe nothing writes to. */
    int fds[2];
    pipe2_(fds);
    if (alarm_in(1000, 0) != 0) xexit(131);
    u64 left[4] = {9, 9, 9, 9};
    if (sc(SYS_getitimer, 0, (i64)left, 0, 0, 0, 0) != 0) xexit(132);
    if (left[0] != 0 || left[1] != 0 || left[2] != 0 || left[3] == 0 || left[3] > 1000000) xexit(133);
    if (alarm_in(50, 0) != 0) xexit(134);
    char b;
    u64 t0 = guest_ticks();
    cut_short(sc(SYS_read, fds[0], (i64)&b, 1, 0, 0, 0), t0, 1, 135);
    if (sc(SYS_getitimer, 0, (i64)left, 0, 0, 0, 0) != 0) xexit(138);
    if (left[2] != 0 || left[3] != 0) xexit(139);
    /* A sleep. */
    if (alarm_in(50, 0) != 0) xexit(140);
    u64 ts[2] = {30, 0};
    t0 = guest_ticks();
    cut_short(sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0), t0, 2, 141);
    /* A futex wait with no time limit. */
    static volatile int word;
    if (alarm_in(50, 0) != 0) xexit(144);
    t0 = guest_ticks();
    cut_short(sc(SYS_futex, (i64)&word, 0 | 128, 0, 0, 0, 0), t0, 3, 145);
    /* An interval: its handler runs again until the timer is stopped. */
    if (alarm_in(10, 10) != 0) xexit(148);
    u64 none = 0;
    while (runs < 6) {
        if (sc(SYS_rt_sigsuspend, (i64)&none, 8, 0, 0, 0, 0) != -EINTR) xexit(149);
    }
    if (alarm_in(0, 0) != 0) xexit(150);
    put("alarm ok\n");
}

static void alarmkill_case(void) {
    if (alarm_in(20, 0) != 0) xexit(160);
    nap(30000);
    xexit(161);
}

/* A POSIX timer on CLOCK_REALTIME that signals SIGALRM, made as glibc's `timer_create` makes it
   for a NULL `sigevent`, and set to `ms` from now: its ID. */
static int timer_in(u64 ms) {
    u64 sev[8] = {0, (u64)SIGALRM, 0, 0, 0, 0, 0, 0}; /* value 0, signo, SIGEV_SIGNAL */
    int id = -1;
    if (sc(SYS_timer_create, 0, (i64)sev, (i64)&id, 0, 0, 0) != 0) xexit(170);
    u64 t[4] = {0, 0, ms / 1000, (ms % 1000) * 1000000};
    if (sc(SYS_timer_settime, id, 0, (i64)t, 0, 0, 0) != 0) xexit(171);
    return id;
}

static volatile i64 monitored;

static void timeout_handler(int sig, int *info, char *uc) {
    (void)uc;
    runs++;
    got_sig = sig;
    got_code = info[2];
    got_pid = info[4]; /* the timer's ID */
    sc(SYS_kill, monitored, SIGTERM, 0, 0, 0, 0);
}

/* As coreutils' `timeout 1 sleep 5`: the child sleeps, the parent sets a timer and waits with
   `wait4` and `rt_sigsuspend`, and its handler ends the child. */
static void timeout_case(void) {
    if (sigaction(SIGALRM, (u64)timeout_handler, 0) != 0) xexit(172);
    if (block(SIGALRM, 0) != 0) xexit(173);
    i64 pid = fork();
    if (pid < 0) xexit(174);
    if (pid == 0) {
        nap(30000);
        xexit(3);
    }
    monitored = pid;
    int id = timer_in(50);
    u64 none = 0;
    int status = -1;
    u64 t0 = guest_ticks();
    for (;;) {
        i64 r = sc(SYS_wait4, pid, (i64)&status, 1 /* WNOHANG */, 0, 0, 0);
        if (r == pid) break;
        if (r != 0) xexit(175);
        if (sc(SYS_rt_sigsuspend, (i64)&none, 8, 0, 0, 0, 0) != -EINTR) xexit(176);
    }
    if ((guest_ticks() - t0) / guest_ticks_per_second() >= 5) xexit(177);
    if (status != SIGTERM) xexit(178);
    if (runs != 1 || got_sig != SIGALRM || got_code != -2 || got_pid != id) xexit(179);
    if (sc(SYS_timer_delete, id, 0, 0, 0, 0, 0) != 0) xexit(180);
    put("timeout ok\n");
}

static void timerkill_case(void) {
    timer_in(20);
    nap(30000);
    xexit(181);
}

static void mask_case(void) {
    if (sigaction(SIGUSR1, (u64)handler, 0) != 0) xexit(40);
    if (block(SIGUSR1, 0) != 0) xexit(41);
    if (tgkill(mypid(), mytid(), SIGUSR1) != 0) xexit(42);
    if (runs != 0) xexit(43);
    u64 pending = 0;
    if (sc(SYS_rt_sigpending, (i64)&pending, 8, 0, 0, 0, 0) != 0) xexit(44);
    if (!(pending & (1UL << (SIGUSR1 - 1)))) xexit(45);
    if (block(SIGUSR1, 1) != 0) xexit(46);
    if (runs != 1) xexit(47);
    put("mask ok\n");
}

static u64 mask_now(void) {
    u64 old = 0;
    if (sc(SYS_rt_sigprocmask, 0, 0, (i64)&old, 8, 0, 0) != 0) xexit(99);
    return old;
}

/* As a shell's `wait`: SIGUSR1 and SIGCHLD blocked, then a wait with neither blocked,
   which a signal from a thread ends, then one that a child's end ends. Each time the handler runs,
   the call is EINTR, and the mask is the thread's own again. */
static void suspend_case(void) {
    if (sigaction(SIGUSR1, (u64)handler, 0) != 0) xexit(110);
    if (sigaction(SIGCHLD, (u64)handler, 0) != 0) xexit(111);
    u64 own = (1UL << (SIGUSR1 - 1)) | (1UL << (SIGCHLD - 1));
    if (sc(SYS_rt_sigprocmask, 2, (i64)&own, 0, 8, 0, 0) != 0) xexit(112);
    threads[2].arg = (u64)mytid();
    if (spawn(2, signaller) < 0) xexit(113);
    u64 none = 0;
    if (sc(SYS_rt_sigsuspend, (i64)&none, 8, 0, 0, 0, 0) != -EINTR) xexit(114);
    join(2);
    if (runs != 1 || got_sig != SIGUSR1) xexit(115);
    if (mask_now() != own) xexit(116);
    i64 pid = fork();
    if (pid < 0) xexit(117);
    if (pid == 0) {
        nap(50);
        xexit(7);
    }
    if (sc(SYS_rt_sigsuspend, (i64)&none, 8, 0, 0, 0, 0) != -EINTR) xexit(118);
    if (runs != 2 || got_sig != SIGCHLD) xexit(119);
    if (mask_now() != own) xexit(120);
    if (reap(pid) != 7 << 8) xexit(121);
    put("suspend ok\n");
}

static void kill_case(void) {
    int up[2];
    pipe2_(up);
    i64 pid = fork();
    if (pid < 0) xexit(50);
    if (pid == 0) {
        /* Tells its parent it runs, then never calls the sentry. */
        char b = 'x';
        sc(SYS_write, up[1], (i64)&b, 1, 0, 0, 0);
        for (;;) __asm__ volatile("");
    }
    char b;
    if (sc(SYS_read, up[0], (i64)&b, 1, 0, 0, 0) != 1) xexit(51);
    if (sc(SYS_kill, pid, SIGKILL, 0, 0, 0, 0) != 0) xexit(52);
    int st = reap(pid);
    if (st != SIGKILL) xexit(53); /* WIFSIGNALED, WTERMSIG 9, no exit code */
    pid = fork();
    if (pid < 0) xexit(54);
    if (pid == 0) {
        sc(SYS_kill, mypid(), SIGTERM, 0, 0, 0, 0);
        xexit(0); /* not reached */
    }
    st = reap(pid);
    if (st != SIGTERM) xexit(55);
    put("kill ok\n");
}

static void pipe_case(void) {
    int fds[2];
    pipe2_(fds);
    xclose(fds[0]);
    char b = 'x';
    if (sigaction(SIGPIPE, SIG_IGN, 0) != 0) xexit(60);
    if (sc(SYS_write, fds[1], (i64)&b, 1, 0, 0, 0) != -EPIPE) xexit(61);
    if (sigaction(SIGPIPE, 0, 0) != 0) xexit(62);
    i64 pid = fork();
    if (pid < 0) xexit(63);
    if (pid == 0) {
        sc(SYS_write, fds[1], (i64)&b, 1, 0, 0, 0);
        xexit(0); /* not reached: the write ends the process */
    }
    if (reap(pid) != SIGPIPE) xexit(64);
    put("pipe ok\n");
}

static void chld_case(void) {
    if (sigaction(SIGCHLD, (u64)handler, 0) != 0) xexit(70);
    i64 pid = fork();
    if (pid < 0) xexit(71);
    if (pid == 0) xexit(5);
    int st = reap(pid);
    if (st != (5 << 8)) xexit(72);
    if (runs != 1) xexit(73);
    if (got_sig != SIGCHLD || got_code != 1) xexit(74);
    if (got_pid != (int)pid || got_status != 5) xexit(75);
    put("chld ok\n");
}

static void chldsleep_case(void) {
    if (sigaction(SIGCHLD, (u64)handler, 0) != 0) xexit(70);
    i64 pid = fork();
    if (pid < 0) xexit(71);
    if (pid == 0) xexit(5);
    nap(100);
    int st = reap(pid);
    if (st != (5 << 8)) xexit(72);
    if (runs != 1) xexit(73);
    put("chldsleep ok\n");
}

static char altstack[16384] __attribute__((aligned(16)));

static void altstack_case(void) {
    u64 ss[3] = {(u64)altstack, 0, sizeof altstack};
    if (sc(SYS_sigaltstack, (i64)ss, 0, 0, 0, 0, 0) != 0) xexit(80);
    if (sigaction(SIGUSR1, (u64)handler, SA_ONSTACK) != 0) xexit(81);
    if (tgkill(mypid(), mytid(), SIGUSR1) != 0) xexit(82);
    if (runs != 1) xexit(83);
    if (handler_sp < (u64)altstack || handler_sp >= (u64)altstack + sizeof altstack) xexit(84);
    put("altstack ok\n");
}

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static void bench_case(u64 rounds) {
    if (sigaction(SIGUSR1, (u64)handler, 0) != 0) xexit(90);
    i64 pid = mypid(), tid = mytid();
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < rounds; i++) tgkill(pid, tid, SIGUSR1);
    u64 ticks = guest_ticks() - t0;
    if (runs != (int)rounds) xexit(91);
    put("{\"signal\":");
    put_u64(ticks);
    put(",\"rounds\":");
    put_u64(rounds);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(1);
    const char *c = argv[1];
    if (same(c, "handler")) handler_case();
    else if (same(c, "eintr")) eintr_case(0, 0);
    else if (same(c, "restart")) eintr_case(SA_RESTART, 1);
    else if (same(c, "spin")) spin_case();
    else if (same(c, "sleep")) sleep_case();
    else if (same(c, "mask")) mask_case();
    else if (same(c, "kill")) kill_case();
    else if (same(c, "pipe")) pipe_case();
    else if (same(c, "chld")) chld_case();
    else if (same(c, "altstack")) altstack_case();
    else if (same(c, "chldsleep")) chldsleep_case();
    else if (same(c, "suspend")) suspend_case();
    else if (same(c, "alarm")) alarm_case();
    else if (same(c, "alarmkill")) alarmkill_case();
    else if (same(c, "timeout")) timeout_case();
    else if (same(c, "timerkill")) timerkill_case();
    else if (same(c, "bench") && argc > 2) bench_case(number(argv[2]));
    else xexit(2);
}
