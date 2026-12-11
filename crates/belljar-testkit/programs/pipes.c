/* Pipes and duplicates in a world (ADR 0033). The first argument is the case:

     self         a pipe in one thread: bytes written are read back; standard output pointed at
                  the pipe with dup2 and back; prints "got: through the pipe"
     threads N    a second thread writes N bytes of a pattern into a pipe in pieces of 10,000 and
                  closes it; the first reads to the end and checks every byte; prints "pipe ok N"
     bench M      M rounds of a 4 KiB write and read in one thread, then M round trips of one
                  byte between two threads over two pipes; prints
                  {"write_read","round_trip","rounds","frequency"}, ticks for all the rounds

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_dup3 24
#define SYS_pipe2 59
#define SYS_dup 23

static i64 xpipe(int fds[2]) { return sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0); }
static i64 xdup(int fd) { return sc(SYS_dup, fd, 0, 0, 0, 0, 0); }
static i64 xdup2(int old, int new) { return sc(SYS_dup3, old, new, 0, 0, 0, 0); }

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static char buf[1 << 16];

static void self_case(void) {
    int p[2];
    if (xpipe(p) != 0) xexit(10);
    if (xwrite(p[1], "ab", 2) != 2) xexit(11);
    if (xread(p[0], buf, sizeof buf) != 2 || buf[0] != 'a' || buf[1] != 'b') xexit(12);
    int saved = (int)xdup(1);
    if (saved < 0) xexit(13);
    if (xdup2(p[1], 1) != 1) xexit(14);
    put("through the pipe");
    if (xdup2(saved, 1) != 1) xexit(15);
    xclose(saved);
    i64 n = xread(p[0], buf, sizeof buf);
    if (n != 16) xexit(16);
    put("got: ");
    xwrite(1, buf, (u64)n);
    put("\n");
}

static int pipe_fds[2];
static u64 total;

static void writer(struct thread *t) {
    (void)t;
    static char chunk[10000];
    u64 done = 0;
    while (done < total) {
        u64 n = total - done < sizeof chunk ? total - done : sizeof chunk;
        for (u64 i = 0; i < n; i++) chunk[i] = (char)((done + i) % 251);
        if (xwrite(pipe_fds[1], chunk, n) != (i64)n) xexit(20);
        done += n;
    }
    xclose(pipe_fds[1]);
}

static void threads_case(u64 n) {
    total = n;
    if (xpipe(pipe_fds) != 0) xexit(21);
    if (spawn(1, writer) <= 0) xexit(22);
    u64 got = 0;
    for (;;) {
        i64 r = xread(pipe_fds[0], buf, sizeof buf);
        if (r < 0) xexit(23);
        if (r == 0) break;
        for (i64 i = 0; i < r; i++) {
            if (buf[i] != (char)((got + (u64)i) % 251)) xexit(24);
        }
        got += (u64)r;
    }
    if (got != n) xexit(25);
    join(1);
    put("pipe ok ");
    put_u64(n);
    put("\n");
}

static int ping[2], pong[2];
static u64 rounds;

static void echo(struct thread *t) {
    (void)t;
    char c;
    for (u64 i = 0; i < rounds; i++) {
        if (xread(ping[0], &c, 1) != 1) xexit(30);
        if (xwrite(pong[1], &c, 1) != 1) xexit(31);
    }
}

static void bench_case(u64 m) {
    int p[2];
    if (xpipe(p) != 0) xexit(32);
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        if (xwrite(p[1], buf, 4096) != 4096) xexit(33);
        if (xread(p[0], buf, 4096) != 4096) xexit(34);
    }
    u64 write_read = guest_ticks() - t0;
    rounds = m;
    if (xpipe(ping) != 0 || xpipe(pong) != 0) xexit(35);
    if (spawn(1, echo) <= 0) xexit(36);
    char c = 'x';
    t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        if (xwrite(ping[1], &c, 1) != 1) xexit(37);
        if (xread(pong[0], &c, 1) != 1) xexit(38);
    }
    u64 round_trip = guest_ticks() - t0;
    join(1);
    put("{\"write_read\":");
    put_u64(write_read);
    put(",\"round_trip\":");
    put_u64(round_trip);
    put(",\"rounds\":");
    put_u64(m);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    if (same(argv[1], "self")) self_case();
    else if (same(argv[1], "threads") && argc > 2) threads_case(number(argv[2]));
    else if (same(argv[1], "bench") && argc > 2) bench_case(number(argv[2]));
    else xexit(3);
}
