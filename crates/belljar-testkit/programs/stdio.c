/* The first program's start and its standard streams (ADR hf8d). The first argument is the case:

     cwd      prints the working folder, then a line
     streams  writes "out" to descriptor 1 and "err" to 2, prints "fifo" when descriptor 1 is a
              pipe and "notty" when it is not a terminal, then copies its input to its output,
              read with `readv` into a buffer of 3 bytes and one of 64, and prints "end"
     slow     prints "first", sleeps 500 ms, then prints "second"

   The exit status is 0, or the number of the check that failed. */
#include "sys.h"

#define SYS_getcwd 17
#define SYS_ioctl 29
#define SYS_fstat 80
#define SYS_readv 65
#define SYS_nanosleep 101
#define TCGETS 0x5401
#define S_IFMT 0170000
#define S_IFIFO 0010000

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static void cwd_case(void) {
    char buf[256];
    if (sc(SYS_getcwd, (i64)buf, sizeof buf, 0, 0, 0, 0) <= 0) xexit(10);
    put(buf);
    put("\n");
}

static void streams_case(void) {
    if (xwrite(1, "out\n", 4) != 4) xexit(20);
    if (xwrite(2, "err\n", 4) != 4) xexit(21);
    u64 st[16];
    if (sc(SYS_fstat, 1, (i64)st, 0, 0, 0, 0) != 0) xexit(22);
    unsigned mode = ((unsigned *)st)[4];
    if ((mode & S_IFMT) == S_IFIFO) put("fifo\n");
    char termios[64];
    if (sc(SYS_ioctl, 1, TCGETS, (i64)termios, 0, 0, 0) == -25) put("notty\n");
    char small[3], big[64];
    for (;;) {
        u64 iov[4] = {(u64)small, sizeof small, (u64)big, sizeof big};
        i64 got = sc(SYS_readv, 0, (i64)iov, 2, 0, 0, 0);
        if (got < 0) xexit(23);
        if (got == 0) break;
        u64 first = got < 3 ? (u64)got : 3;
        xwrite(1, small, first);
        if ((u64)got > first) xwrite(1, big, (u64)got - first);
    }
    put("end\n");
}

static void slow_case(void) {
    put("first\n");
    u64 ts[2] = {0, 500000000};
    sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    put("second\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(1);
    const char *c = argv[1];
    if (same(c, "cwd")) cwd_case();
    else if (same(c, "streams")) streams_case();
    else if (same(c, "slow")) slow_case();
    else xexit(2);
}
