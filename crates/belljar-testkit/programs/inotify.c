/* inotify in a world with a layer (ADR 0072). The first argument is the case:

     watch        a thread makes, writes, closes, renames and removes a file in a watched folder
                  after 20 ms, while the first waits in a blocking `read` of the instance; the
                  events come in order, the rename's two with one cookie; prints "watch ok"
     bench M      M one-byte writes to a file, then M more with its folder watched for
                  IN_MODIFY; prints {"write","write_watched","rounds","frequency"}, the ticks of
                  each M
     plain M      the first M writes alone, with no inotify call, so a world without inotify
                  runs it too; prints {"write","rounds","frequency"}

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_inotify_init1 26
#define SYS_inotify_add_watch 27
#define SYS_mkdirat 34
#define SYS_unlinkat 35
#define SYS_renameat 38
#define SYS_pwrite64 68
#define O_WRONLY 1
#define O_CREAT 0100
#define O_NONBLOCK 04000
#define IN_MODIFY 0x2
#define IN_CLOSE_WRITE 0x8
#define IN_MOVED_FROM 0x40
#define IN_MOVED_TO 0x80
#define IN_CREATE 0x100
#define IN_DELETE 0x200

struct timespec { i64 sec; i64 nsec; };
struct event { int wd; unsigned mask; unsigned cookie; unsigned len; };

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

static void changer(struct thread *t) {
    (void)t;
    sleep_ns(20000000);
    i64 f = sc(SYS_openat, AT_FDCWD, (i64)"w/a", O_WRONLY | O_CREAT, 0644, 0, 0);
    if (f < 0) xexit(40);
    if (xwrite((int)f, "x", 1) != 1) xexit(41);
    xclose(f);
    if (sc(SYS_renameat, AT_FDCWD, (i64)"w/a", AT_FDCWD, (i64)"w/b", 0, 0) != 0) xexit(42);
    if (sc(SYS_unlinkat, AT_FDCWD, (i64)"w/b", 0, 0, 0, 0) != 0) xexit(43);
}

static char buf[4096] __attribute__((aligned(8)));

static void watch_case(void) {
    static const unsigned want[] = {IN_CREATE, IN_MODIFY, IN_CLOSE_WRITE, IN_MOVED_FROM, IN_MOVED_TO, IN_DELETE};
    static const char *names[] = {"a", "a", "a", "a", "b", "b"};
    i64 fd = sc(SYS_inotify_init1, 0, 0, 0, 0, 0, 0);
    if (fd < 0) xexit(10);
    if (sc(SYS_mkdirat, AT_FDCWD, (i64)"w", 0755, 0, 0, 0) != 0) xexit(11);
    i64 wd = sc(SYS_inotify_add_watch, fd, (i64)"w",
                IN_CREATE | IN_MODIFY | IN_CLOSE_WRITE | IN_MOVED_FROM | IN_MOVED_TO | IN_DELETE, 0, 0, 0);
    if (wd != 1) xexit(12);
    if (spawn(1, changer) <= 0) xexit(13);
    u64 freq = guest_ticks_per_second();
    u64 t0 = guest_ticks();
    int seen = 0;
    unsigned cookie = 0;
    while (seen < 6) {
        i64 n = xread(fd, buf, sizeof buf);
        if (n <= 0) xexit(14);
        if (seen == 0 && (guest_ticks() - t0) * 1000 < freq * 15) xexit(15);
        for (i64 at = 0; at < n;) {
            struct event *e = (struct event *)(buf + at);
            const char *name = buf + at + sizeof *e;
            if (seen >= 6 || e->wd != wd || e->mask != want[seen] || e->len == 0 || !same(name, names[seen])) xexit(20 + seen);
            if (e->mask == IN_MOVED_FROM) cookie = e->cookie;
            if (e->mask == IN_MOVED_TO && (cookie == 0 || e->cookie != cookie)) xexit(30);
            at += (i64)sizeof *e + e->len;
            seen++;
        }
    }
    join(1);
    put("watch ok\n");
}

static void bench_case(u64 m, int watch) {
    if (sc(SYS_mkdirat, AT_FDCWD, (i64)"w", 0755, 0, 0, 0) != 0) xexit(50);
    i64 f = sc(SYS_openat, AT_FDCWD, (i64)"w/f", O_WRONLY | O_CREAT, 0644, 0, 0);
    if (f < 0) xexit(51);
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++)
        if (sc(SYS_pwrite64, f, (i64)"x", 1, 0, 0, 0) != 1) xexit(52);
    u64 plain = guest_ticks() - t0;
    if (!watch) {
        put("{\"write\":");
        put_u64(plain);
        put(",\"rounds\":");
        put_u64(m);
        put(",\"frequency\":");
        put_u64(guest_ticks_per_second());
        put("}\n");
        return;
    }
    i64 fd = sc(SYS_inotify_init1, O_NONBLOCK, 0, 0, 0, 0, 0);
    if (fd < 0 || sc(SYS_inotify_add_watch, fd, (i64)"w", IN_MODIFY, 0, 0, 0) != 1) xexit(53);
    t0 = guest_ticks();
    for (u64 i = 0; i < m; i++)
        if (sc(SYS_pwrite64, f, (i64)"x", 1, 0, 0, 0) != 1) xexit(54);
    u64 watched = guest_ticks() - t0;
    /* The writes merged into one event, not yet read. */
    i64 n = xread(fd, buf, sizeof buf);
    if (n != (i64)sizeof(struct event) + 16 || ((struct event *)buf)->mask != IN_MODIFY) xexit(55);
    put("{\"write\":");
    put_u64(plain);
    put(",\"write_watched\":");
    put_u64(watched);
    put(",\"rounds\":");
    put_u64(m);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    if (same(argv[1], "watch")) watch_case();
    else if (same(argv[1], "bench") && argc > 2) bench_case(number(argv[2]), 1);
    else if (same(argv[1], "plain") && argc > 2) bench_case(number(argv[2]), 0);
    else xexit(3);
}
