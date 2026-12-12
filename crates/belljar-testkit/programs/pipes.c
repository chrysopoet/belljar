/* Pipes and duplicates in a world (ADR 0033). The first argument is the case:

     self         a pipe in one thread: bytes written are read back; standard output pointed at
                  the pipe with dup2 and back; prints "got: through the pipe"
     threads N    a second thread writes N bytes of a pattern into a pipe in pieces of 10,000 and
                  closes it; the first reads to the end and checks every byte; prints "pipe ok N"
     poll         a `ppoll` of a pipe waits for a write from a thread that sleeps first, then for
                  the writer's close, and a `ppoll` with a limit gives up on time with no events;
                  prints "poll ok"
     pollbench M  M round trips of one byte between two threads over two pipes, each waiting
                  in `ppoll` before it reads; prints {"round_trip","rounds","frequency"}
     select       the poll case with `pselect6` (ADR 0073): a wait for a write, with a signal
                  mask, gives the read set back with the pipe in it; a limit with nothing to wait
                  for gives 0, the set emptied and the time left 0; prints "select ok"
     selectbench M  the pollbench case with each waiting in `pselect6`
     sockbench M  M round trips of one byte between two threads over a pair of connected
                  sockets, with `sendto` and `recvfrom`; prints {"round_trip","rounds","frequency"}
     many         126 pipes open at once, in every block of the pipes' buffers; 64 KiB written
                  into each fills it, and every byte read back is its pipe's (ADR 0063); prints
                  "many ok 126"
     bench M      M rounds of a 4 KiB write and read in one thread, then M round trips of one
                  byte between two threads over two pipes; prints
                  {"write_read","round_trip","rounds","frequency"}, ticks for all the rounds

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_dup3 24
#define SYS_pipe2 59
#define SYS_dup 23
#define SYS_ppoll 73
#define SYS_pselect6 72
#define SYS_socketpair 199
#define SYS_sendto 206
#define SYS_recvfrom 207
#define AF_UNIX 1
#define SOCK_SEQPACKET 5
#define SYS_nanosleep 101
#define POLLIN 1
#define POLLHUP 0x10

static i64 xpipe(int fds[2]) { return sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0); }
static i64 xdup(int fd) { return sc(SYS_dup, fd, 0, 0, 0, 0, 0); }
static i64 xdup2(int old, int new) { return sc(SYS_dup3, old, new, 0, 0, 0, 0); }

struct pollfd { int fd; short events; short revents; };
struct timespec { i64 sec; i64 nsec; };

/* ppoll of one descriptor for input, with a limit in nanoseconds, or none when 0. */
static i64 poll_in(int fd, u64 limit_ns, short *revents) {
    struct pollfd p = { fd, POLLIN, 0 };
    struct timespec ts = { (i64)(limit_ns / 1000000000), (i64)(limit_ns % 1000000000) };
    i64 r = sc(SYS_ppoll, (i64)&p, 1, limit_ns ? (i64)&ts : 0, 0, 8, 0);
    *revents = p.revents;
    return r;
}

static void sleep_ns(u64 ns) {
    struct timespec ts = { (i64)(ns / 1000000000), (i64)(ns % 1000000000) };
    sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
}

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

#define MANY 126
static int many_fds[MANY][2];

static void many_case(void) {
    for (int i = 0; i < MANY; i++) {
        if (xpipe(many_fds[i]) != 0) xexit(70);
    }
    for (int i = 0; i < MANY; i++) {
        for (u64 j = 0; j < sizeof buf; j++) buf[j] = (char)(i + j % 7);
        if (xwrite(many_fds[i][1], buf, sizeof buf) != (i64)sizeof buf) xexit(71);
    }
    for (int i = 0; i < MANY; i++) {
        u64 got = 0;
        while (got < sizeof buf) {
            i64 r = xread(many_fds[i][0], buf + got, sizeof buf - got);
            if (r <= 0) xexit(72);
            got += (u64)r;
        }
        for (u64 j = 0; j < sizeof buf; j++) {
            if (buf[j] != (char)(i + j % 7)) xexit(73);
        }
    }
    put("many ok ");
    put_u64(MANY);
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

static int late[2];

static void late_writer(struct thread *t) {
    (void)t;
    sleep_ns(20000000);
    if (xwrite(late[1], "z", 1) != 1) xexit(40);
    sleep_ns(20000000);
    xclose(late[1]);
}

static void poll_case(void) {
    short rev;
    if (xpipe(late) != 0) xexit(41);
    if (spawn(1, late_writer) <= 0) xexit(42);
    u64 freq = guest_ticks_per_second();
    u64 t0 = guest_ticks();
    /* Nothing is ready: the poll waits for the writer's byte, about 20 ms. */
    if (poll_in(late[0], 0, &rev) != 1 || rev != POLLIN) xexit(43);
    if ((guest_ticks() - t0) * 1000 < freq * 15) xexit(44);
    char c;
    if (xread(late[0], &c, 1) != 1 || c != 'z') xexit(45);
    /* Then for the close, about 20 ms more. */
    if (poll_in(late[0], 0, &rev) != 1 || rev != POLLHUP) xexit(46);
    join(1);
    /* A limit with nothing to wait for: 0 events, after about 30 ms. */
    int idle[2];
    if (xpipe(idle) != 0) xexit(47);
    t0 = guest_ticks();
    if (poll_in(idle[0], 30000000, &rev) != 0 || rev != 0) xexit(48);
    u64 waited = guest_ticks() - t0;
    if (waited * 1000 < freq * 25 || waited * 1000 > freq * 2000) xexit(49);
    put("poll ok\n");
}

/* pselect6 of one descriptor for input, with a limit in nanoseconds, or none when 0. Gives
   the answer, and the time left in *left when there is a limit. */
static i64 select_in(int fd, u64 limit_ns, u64 *left) {
    u64 set[2] = {0, 0};
    set[fd / 64] = 1ull << (fd % 64);
    struct timespec ts = { (i64)(limit_ns / 1000000000), (i64)(limit_ns % 1000000000) };
    u64 mask = 1ull << (10 - 1); /* SIGUSR1 blocked while it waits */
    struct { u64 *ss; u64 len; } sig = { &mask, 8 };
    i64 r = sc(SYS_pselect6, fd + 1, (i64)set, 0, 0, limit_ns ? (i64)&ts : 0, (i64)&sig);
    if (left) *left = (u64)ts.sec * 1000000000 + (u64)ts.nsec;
    if (r == 1 && set[fd / 64] != 1ull << (fd % 64)) return -1000;
    if (r == 0 && (set[0] | set[1]) != 0) return -1001;
    return r;
}

static void select_case(void) {
    if (xpipe(late) != 0) xexit(101);
    if (spawn(1, late_writer) <= 0) xexit(102);
    u64 freq = guest_ticks_per_second();
    u64 t0 = guest_ticks();
    /* Nothing is ready: the call waits for the writer's byte, about 20 ms. */
    if (select_in(late[0], 0, 0) != 1) xexit(103);
    if ((guest_ticks() - t0) * 1000 < freq * 15) xexit(104);
    char c;
    if (xread(late[0], &c, 1) != 1 || c != 'z') xexit(105);
    /* Then for the close, which reads as ready. */
    if (select_in(late[0], 0, 0) != 1) xexit(106);
    join(1);
    /* A limit with nothing to wait for: 0, after about 30 ms, with no time left. */
    int idle[2];
    if (xpipe(idle) != 0) xexit(107);
    u64 left = 1;
    t0 = guest_ticks();
    if (select_in(idle[0], 30000000, &left) != 0) xexit(108);
    u64 waited = guest_ticks() - t0;
    if (waited * 1000 < freq * 25 || waited * 1000 > freq * 2000) xexit(109);
    if (left != 0) xexit(110);
    /* A ready descriptor with a long limit: at once, nearly all of it left. */
    if (xwrite(idle[1], "y", 1) != 1) xexit(111);
    if (select_in(idle[0], 5000000000ull, &left) != 1) xexit(112);
    if (left == 0 || left > 5000000000ull) xexit(113);
    put("select ok\n");
}

static void select_echo(struct thread *t) {
    (void)t;
    char c;
    for (u64 i = 0; i < rounds; i++) {
        if (select_in(ping[0], 0, 0) != 1) xexit(114);
        if (xread(ping[0], &c, 1) != 1) xexit(115);
        if (xwrite(pong[1], &c, 1) != 1) xexit(116);
    }
}

static void select_bench_case(u64 m) {
    rounds = m;
    if (xpipe(ping) != 0 || xpipe(pong) != 0) xexit(117);
    if (spawn(1, select_echo) <= 0) xexit(118);
    char c = 'x';
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        if (xwrite(ping[1], &c, 1) != 1) xexit(119);
        if (select_in(pong[0], 0, 0) != 1) xexit(120);
        if (xread(pong[0], &c, 1) != 1) xexit(121);
    }
    u64 ticks = guest_ticks() - t0;
    join(1);
    put("{\"round_trip\":");
    put_u64(ticks);
    put(",\"rounds\":");
    put_u64(m);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

static void poll_echo(struct thread *t) {
    (void)t;
    char c;
    short rev;
    for (u64 i = 0; i < rounds; i++) {
        if (poll_in(ping[0], 0, &rev) != 1) xexit(50);
        if (xread(ping[0], &c, 1) != 1) xexit(51);
        if (xwrite(pong[1], &c, 1) != 1) xexit(52);
    }
}

static void poll_bench_case(u64 m) {
    rounds = m;
    if (xpipe(ping) != 0 || xpipe(pong) != 0) xexit(53);
    if (spawn(1, poll_echo) <= 0) xexit(54);
    char c = 'x';
    short rev;
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        if (xwrite(ping[1], &c, 1) != 1) xexit(55);
        if (poll_in(pong[0], 0, &rev) != 1) xexit(56);
        if (xread(pong[0], &c, 1) != 1) xexit(57);
    }
    u64 ticks = guest_ticks() - t0;
    join(1);
    put("{\"round_trip\":");
    put_u64(ticks);
    put(",\"rounds\":");
    put_u64(m);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

static int pair[2];

static void sock_echo(struct thread *t) {
    (void)t;
    char c;
    for (u64 i = 0; i < rounds; i++) {
        if (sc(SYS_recvfrom, pair[1], (i64)&c, 1, 0, 0, 0) != 1) xexit(60);
        if (sc(SYS_sendto, pair[1], (i64)&c, 1, 0, 0, 0) != 1) xexit(61);
    }
}

static void sock_bench_case(u64 m) {
    rounds = m;
    if (sc(SYS_socketpair, AF_UNIX, SOCK_SEQPACKET, 0, (i64)pair, 0, 0) != 0) xexit(62);
    if (spawn(1, sock_echo) <= 0) xexit(63);
    char c = 'x';
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        if (sc(SYS_sendto, pair[0], (i64)&c, 1, 0, 0, 0) != 1) xexit(64);
        if (sc(SYS_recvfrom, pair[0], (i64)&c, 1, 0, 0, 0) != 1) xexit(65);
    }
    u64 ticks = guest_ticks() - t0;
    join(1);
    put("{\"round_trip\":");
    put_u64(ticks);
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
    else if (same(argv[1], "poll")) poll_case();
    else if (same(argv[1], "select")) select_case();
    else if (same(argv[1], "selectbench") && argc > 2) select_bench_case(number(argv[2]));
    else if (same(argv[1], "sockbench") && argc > 2) sock_bench_case(number(argv[2]));
    else if (same(argv[1], "pollbench") && argc > 2) poll_bench_case(number(argv[2]));
    else if (same(argv[1], "bench") && argc > 2) bench_case(number(argv[2]));
    else if (same(argv[1], "many")) many_case();
    else xexit(3);
}
