/* A world to clone: `pause MIB` maps MIB MiB and fills every 4 KiB page with the pattern 1,
   prints `ready MIB`, and reads its standard input, where a snapshot keeps it. Then it obeys the
   input, a word at a time:
     r      prints `sum=N`, a checksum of the whole memory (one word in each page)
     f      prints the first 64 bytes at most of README.md in the mounted image
     w K    writes the pattern 2 into the first K MiB
     s MS   sleeps MS milliseconds, so a measurement can read the process's footprint
     t      prints the guest's ticks since its counter started, as `ticks=N`
     e      checks a ready pipe and a pending signal while a sibling sleeps
     v      same, checking virtual time in a deterministic run
   and ends with status 0 at the end of its input, printing `read N` with the input's length.
   `thread` adds a busy sibling. `pool` adds two waiting workers and a sleeper. */
#include "clone.h"

static void busy(struct thread *t) {
    (void)t;
    for (;;) __asm__ volatile("yield");
}

static volatile int gate;
static void worker(struct thread *t) {
    __atomic_store_n(&t->seen, 1, __ATOMIC_RELEASE);
    if (t == &threads[2]) {
        i64 ts[2] = {0, 100000000};
        if (sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0)) xexit(11);
        t->arg = 1;
    } else {
        if (futex(&gate, FUTEX_WAIT, 0)) xexit(12);
        t->arg = (u64)__atomic_load_n(&gate, __ATOMIC_ACQUIRE);
    }
}

/* One short sleep gives the sibling a turn to start its longer sleep.
   The ready descriptor and masked signal must not consume the rest of it. */
static void check_time(i64 ns) {
    i64 ts[2];
    /* The guest counts completed sleeps plus one microsecond per call. */
    if (sc(113 /* clock_gettime */, 1, (i64)ts, 0, 0, 0, 0) || ts[0] ||
        ts[1] < ns || ts[1] >= ns + 1000000)
        xexit(20);
}

static void events(int exact) {
    u64 pending = 0;
    if (sc(136 /* rt_sigpending */, (i64)&pending, 8, 0, 0, 0, 0) || pending)
        xexit(30);
    int fds[2];
    if (sc(59 /* pipe2 */, (i64)fds, 0, 0, 0, 0, 0)) xexit(21);
    if (spawn(2, worker) <= 0) xexit(22);
    i64 delay[2] = {0, 1000000};
    if (sc(SYS_nanosleep, (i64)delay, 0, 0, 0, 0, 0)) xexit(23);
    if (exact) check_time(1000000);
    if (xwrite(fds[1], "x", 1) != 1) xexit(24);
    u64 mask = 1UL << 9; /* SIGUSR1 */
    if (sc(135 /* rt_sigprocmask */, 0, (i64)&mask, 0, 8, 0, 0)) xexit(25);
    i64 pid = sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
    i64 tid = sc(SYS_gettid, 0, 0, 0, 0, 0, 0);
    if (sc(131 /* tgkill */, pid, tid, 10, 0, 0, 0)) xexit(26);
    struct { int fd; short events, revents; } p = {fds[0], 1, 0};
    i64 limit[2] = {1, 0};
    if (sc(73 /* ppoll */, (i64)&p, 1, (i64)limit, 0, 8, 0) != 1 || p.revents != 1)
        xexit(27);
    if (sc(136 /* rt_sigpending */, (i64)&pending, 8, 0, 0, 0, 0) || pending != mask)
        xexit(28);
    if (exact) check_time(1000000);
    xclose(fds[0]);
    xclose(fds[1]);
    join(2);
    if (threads[2].arg != 1) xexit(29);
    if (exact) check_time(101000000);
    put("ready pending joined\n");
}

/* Equal deadlines expose a change to the order in which waits were saved. */
static void seeded_worker(struct thread *t) {
    i64 delay[2] = {0, 100000000};
    if (sc(SYS_nanosleep, (i64)delay, 0, 0, 0, 0, 0)) xexit(31);
    put(t == threads ? "first\n" : "second\n");
}

static void sample(void) {
    u64 random;
    i64 ts[2];
    if (sc(278 /* getrandom */, (i64)&random, 8, 0, 0, 0, 0) != 8) xexit(32);
    if (sc(113 /* clock_gettime */, 1, (i64)ts, 0, 0, 0, 0)) xexit(33);
    put_u64(random);
    put(" ");
    put_u64(ts[1]);
    put("\n");
}

static unsigned char *mem;
static u64 size;

static u64 sum(void) {
    u64 s = 0;
    for (u64 i = 0; i < size; i += 4096) s = s * 31 + *(volatile u64 *)(mem + i);
    return s;
}

static void fill(u64 n, u64 value) {
    for (u64 i = 0; i < n; i += 4096) *(volatile u64 *)(mem + i) = value + i;
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(10);
    u64 mib = 0;
    for (const char *s = argv[1]; *s >= '0' && *s <= '9'; s++) mib = mib * 10 + (u64)(*s - '0');
    size = mib << 20;
    mem = (unsigned char *)xmmap(size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if ((i64)mem <= 0) xexit(1);
    fill(size, 1);
    int seeded = argc > 2 && argv[2][0] == 's';
    if (seeded) {
        sample();
        if (spawn(0, seeded_worker) <= 0 || spawn(1, seeded_worker) <= 0) xexit(34);
        i64 delay[2] = {0, 1000000};
        if (sc(SYS_nanosleep, (i64)delay, 0, 0, 0, 0, 0)) xexit(35);
    }
    /* Keep a writable descriptor and its offset across the wait. */
    i64 file = -1;
    if (argc > 2 && argv[2][0] == 'l') {
        file = xopen(AT_FDCWD, "README.md", 2 /* O_RDWR */);
        if (file < 0 || xwrite(file, "A", 1) != 1) xexit(6);
    }
    if (argc > 2 && argv[2][0] == 't' && spawn(0, busy) <= 0) xexit(3);
    int pool = argc > 2 && argv[2][0] == 'p';
    if (pool) {
        for (int i = 0; i < 3; i++) {
            if (spawn(i, worker) <= 0) xexit(3);
            while (!__atomic_load_n(&threads[i].seen, __ATOMIC_ACQUIRE)) __asm__ volatile("yield");
        }
        i64 ts[2] = {0, 10000000};
        sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    }
    put("ready ");
    put_u64(mib);
    put("\n");
    static char input[4096];
    u64 got = 0;
    for (;;) {
        i64 n = xread(0, input + got, sizeof input - 1 - got);
        if (n < 0) xexit(2);
        if (n == 0) break;
        got += (u64)n;
    }
    input[got] = 0;
    if (seeded) {
        sample();
        join(0);
        join(1);
        sample();
    }
    if (pool) {
        __atomic_store_n(&gate, (int)got, __ATOMIC_RELEASE);
        if (futex(&gate, FUTEX_WAKE, 2) != 2) xexit(13);
        for (int i = 0; i < 3; i++) join(i);
        put("workers=");
        put_u64(threads[0].arg + threads[1].arg + threads[2].arg);
        put("\n");
    }
    if (file >= 0) {
        if (!got || xwrite(file, input, 1) != 1) xexit(7);
        xclose(file);
    }
    for (char *p = input; *p;) {
        char c = *p++;
        u64 arg = 0;
        while (*p == ' ') p++;
        while (*p >= '0' && *p <= '9') arg = arg * 10 + (u64)(*p++ - '0');
        while (*p == ' ' || *p == '\n') p++;
        if (c == 'r') {
            put("sum=");
            put_u64(sum());
            put("\n");
        } else if (c == 'f') {
            char buf[64];
            i64 fd = xopen(AT_FDCWD, "README.md", O_RDONLY);
            if (fd < 0) xexit(4);
            i64 n = xread(fd, buf, sizeof buf);
            xclose(fd);
            if (n <= 0) xexit(5);
            xwrite(1, buf, (u64)n);
        } else if (c == 'w') {
            u64 n = arg << 20;
            fill(n < size ? n : size, 2);
        } else if (c == 's') {
            i64 ts[2] = {(i64)(arg / 1000), (i64)(arg % 1000) * 1000000};
            sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
        } else if (c == 'e' || c == 'v') {
            events(c == 'v');
        } else if (c == 't') {
            put("ticks=");
            put_u64(guest_ticks());
            put("\n");
        }
    }
    put("read ");
    put_u64(got);
    put("\n");
    xexit(0);
}
