/* Locks between processes (ADR 0066). The first argument is the case, the second the file to lock
   (a world with a layer for `record`, `deadlock` and `exit`, which take write locks):

     flock FILE     a child's `LOCK_EX | LOCK_NB` on its own description is EAGAIN while its parent
                    holds `LOCK_EX`; its `LOCK_EX` waits until the parent's `LOCK_UN`, and not
                    before; prints "flock ok"
     record FILE    a child's F_SETLK over its parent's write lock is EAGAIN, F_GETLK names the
                    parent's PID and range, and F_SETLKW waits until the parent unlocks; prints
                    "record ok"
     deadlock FILE  the parent holds byte 0 and the child byte 1; while the child waits for byte 0,
                    the parent's F_SETLKW for byte 1 is EDEADLK; prints "deadlock ok"
     exit FILE      the parent's F_SETLKW waits for a child that holds the lock, and takes it when
                    the child ends; prints "exit ok"
     bench N FILE   N `flock` lock and unlock pairs, N F_SETLK read lock and unlock pairs, and N
                    hand-offs of a `flock` lock between two processes (each with a byte through a
                    pipe each way); prints {"flock_pair","record_pair","handoff","rounds",
                    "frequency"}, ticks for all N

   The exit status is 0, or the number of the check that failed. It runs on Linux too, so a
   measurement can compare a world with a container. */
#include "sys.h"

#define SYS_clone 220
#define SYS_nanosleep 101

#define SYS_fcntl 25
#define SYS_flock 32
#define SYS_wait4 260
#define SYS_pipe2 59
#define SYS_ppoll 73
#define O_RDWR 2
#define O_NONBLOCK 04000
#define LOCK_SH 1
#define LOCK_EX 2
#define LOCK_NB 4
#define LOCK_UN 8
#define F_GETLK 5
#define F_SETLK 6
#define F_SETLKW 7
#define F_RDLCK 0
#define F_WRLCK 1
#define F_UNLCK 2
#define EAGAIN 11
#define EDEADLK 35
#define SIGCHLD 17

struct flock_ {
    short type, whence;
    int pad;
    long start, len;
    int pid, pad2;
};

static i64 fork(void) { return sc(SYS_clone, SIGCHLD, 0, 0, 0, 0, 0); }

static i64 xflock(i64 fd, i64 op) { return sc(SYS_flock, fd, op, 0, 0, 0, 0); }

static i64 record(i64 fd, i64 cmd, short type, long start, long len) {
    struct flock_ l = {type, 0, 0, start, len, 0, 0};
    return sc(SYS_fcntl, fd, cmd, (i64)&l, 0, 0, 0);
}

static void say(int fd, char c) {
    if (xwrite(fd, &c, 1) != 1) xexit(90);
}

static char hear(int fd) {
    char c = 0;
    if (xread(fd, &c, 1) != 1) xexit(91);
    return c;
}

/* Whether a byte waits in the read end `fd`, after a pause long enough for a waiter to run. */
static int nothing_yet(int fd) {
    struct { i64 s, ns; } ts = {0, 30 * 1000 * 1000};
    sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
    struct { int fd; short events, revents; } p = {fd, 1, 0};
    struct { i64 s, ns; } zero = {0, 0};
    return sc(SYS_ppoll, (i64)&p, 1, (i64)&zero, 0, 8, 0) == 0;
}

static void pipe_(int fds[2]) {
    if (sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0) != 0) xexit(92);
}

static int reap(i64 pid) {
    int status = -1;
    if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) return 93;
    return (status >> 8) & 0xff;
}

static i64 open_rw(const char *path, i64 flags) {
    i64 fd = xopen(AT_FDCWD, path, flags);
    if (fd < 0) xexit(94);
    return fd;
}

static void flock_case(const char *path) {
    int up[2];
    pipe_(up);
    i64 a = open_rw(path, O_RDONLY);
    if (xflock(a, LOCK_EX) != 0) xexit(10);
    i64 pid = fork();
    if (pid == 0) {
        i64 b = open_rw(path, O_RDONLY);
        if (xflock(b, LOCK_EX | LOCK_NB) != -EAGAIN) xexit(11);
        say(up[1], 'r');
        if (xflock(b, LOCK_EX) != 0) xexit(12);
        say(up[1], 'g');
        xexit(0);
    }
    /* The parent keeps no writer of its own, so a child that fails is an end of input. */
    xclose(up[1]);
    if (hear(up[0]) != 'r') xexit(13);
    if (!nothing_yet(up[0])) xexit(14);
    if (xflock(a, LOCK_UN) != 0) xexit(15);
    if (hear(up[0]) != 'g') xexit(16);
    if (reap(pid) != 0) xexit(17);
    put("flock ok\n");
}

static void record_case(const char *path) {
    int up[2];
    pipe_(up);
    i64 a = open_rw(path, O_RDWR);
    if (record(a, F_SETLK, F_WRLCK, 0, 10) != 0) xexit(20);
    i64 me = sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
    i64 pid = fork();
    if (pid == 0) {
        if (record(a, F_SETLK, F_WRLCK, 5, 1) != -EAGAIN) xexit(21);
        struct flock_ l = {F_RDLCK, 0, 0, 9, 5, 0, 0};
        if (sc(SYS_fcntl, a, F_GETLK, (i64)&l, 0, 0, 0) != 0) xexit(22);
        if (l.type != F_WRLCK || l.start != 0 || l.len != 10 || l.pid != me) xexit(23);
        if (record(a, F_SETLK, F_WRLCK, 10, 5) != 0) xexit(24);
        say(up[1], 'r');
        if (record(a, F_SETLKW, F_WRLCK, 0, 1) != 0) xexit(25);
        say(up[1], 'g');
        xexit(0);
    }
    /* The parent keeps no writer of its own, so a child that fails is an end of input. */
    xclose(up[1]);
    if (hear(up[0]) != 'r') xexit(26);
    if (!nothing_yet(up[0])) xexit(27);
    if (record(a, F_SETLK, F_UNLCK, 0, 10) != 0) xexit(28);
    if (hear(up[0]) != 'g') xexit(29);
    if (reap(pid) != 0) xexit(30);
    put("record ok\n");
}

static void deadlock_case(const char *path) {
    int up[2];
    pipe_(up);
    i64 a = open_rw(path, O_RDWR);
    if (record(a, F_SETLK, F_WRLCK, 0, 1) != 0) xexit(40);
    i64 pid = fork();
    if (pid == 0) {
        if (record(a, F_SETLK, F_WRLCK, 1, 1) != 0) xexit(41);
        say(up[1], 'r');
        if (record(a, F_SETLKW, F_WRLCK, 0, 1) != 0) xexit(42);
        xexit(0);
    }
    /* The parent keeps no writer of its own, so a child that fails is an end of input. */
    xclose(up[1]);
    if (hear(up[0]) != 'r') xexit(43);
    /* Long enough for the child to wait. */
    struct { i64 s, ns; } ts = {0, 30 * 1000 * 1000};
    sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
    if (record(a, F_SETLKW, F_WRLCK, 1, 1) != -EDEADLK) xexit(44);
    if (record(a, F_SETLK, F_UNLCK, 0, 1) != 0) xexit(45);
    if (reap(pid) != 0) xexit(46);
    put("deadlock ok\n");
}

static void exit_case(const char *path) {
    int up[2];
    pipe_(up);
    i64 pid = fork();
    if (pid == 0) {
        i64 c = open_rw(path, O_RDWR);
        if (record(c, F_SETLK, F_WRLCK, 0, 0) != 0) xexit(50);
        say(up[1], 'r');
        struct { i64 s, ns; } ts = {0, 30 * 1000 * 1000};
        sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
        xexit(0);
    }
    /* The parent keeps no writer of its own, so a child that fails is an end of input. */
    xclose(up[1]);
    if (hear(up[0]) != 'r') xexit(51);
    i64 a = open_rw(path, O_RDWR);
    if (record(a, F_SETLK, F_WRLCK, 0, 1) != -EAGAIN) xexit(52);
    if (record(a, F_SETLKW, F_WRLCK, 0, 1) != 0) xexit(53);
    if (reap(pid) != 0) xexit(54);
    put("exit ok\n");
}

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static void bench_case(u64 n, const char *path) {
    i64 a = open_rw(path, O_RDONLY);
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < n; i++) {
        if (xflock(a, LOCK_EX) != 0) xexit(60);
        if (xflock(a, LOCK_UN) != 0) xexit(61);
    }
    u64 flock_pair = guest_ticks() - t0;
    t0 = guest_ticks();
    for (u64 i = 0; i < n; i++) {
        if (record(a, F_SETLK, F_RDLCK, 0, 0) != 0) xexit(62);
        if (record(a, F_SETLK, F_UNLCK, 0, 0) != 0) xexit(63);
    }
    u64 record_pair = guest_ticks() - t0;
    /* The hand-off: the parent holds the lock; each round it lets go, the waiting child takes it,
       says so, lets go and waits to be told; the parent takes it again and tells the child. */
    int up[2], down[2];
    pipe_(up);
    pipe_(down);
    if (xflock(a, LOCK_EX) != 0) xexit(64);
    i64 pid = fork();
    if (pid == 0) {
        i64 b = open_rw(path, O_RDONLY);
        for (u64 i = 0; i < n; i++) {
            if (xflock(b, LOCK_EX) != 0) xexit(65);
            say(up[1], 'g');
            if (xflock(b, LOCK_UN) != 0) xexit(66);
            hear(down[0]);
        }
        xexit(0);
    }
    /* The parent keeps no writer of its own, so a child that fails is an end of input. */
    xclose(up[1]);
    t0 = guest_ticks();
    for (u64 i = 0; i < n; i++) {
        if (xflock(a, LOCK_UN) != 0) xexit(67);
        hear(up[0]);
        if (xflock(a, LOCK_EX) != 0) xexit(68);
        say(down[1], 'n');
    }
    u64 handoff = guest_ticks() - t0;
    if (reap(pid) != 0) xexit(69);
    put("{\"flock_pair\":"); put_u64(flock_pair);
    put(",\"record_pair\":"); put_u64(record_pair);
    put(",\"handoff\":"); put_u64(handoff);
    put(",\"rounds\":"); put_u64(n);
    put(",\"frequency\":"); put_u64(guest_ticks_per_second());
    put("}\n");
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

void c_main(i64 argc, char **argv) {
    if (argc < 3) xexit(1);
    const char *c = argv[1];
    if (same(c, "flock")) flock_case(argv[2]);
    else if (same(c, "record")) record_case(argv[2]);
    else if (same(c, "deadlock")) deadlock_case(argv[2]);
    else if (same(c, "exit")) exit_case(argv[2]);
    else if (same(c, "bench") && argc >= 4) bench_case(number(argv[2]), argv[3]);
    else xexit(2);
}
