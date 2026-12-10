/* Times, in the guest's own ticks, for diagnosis: pure arithmetic (the guest CPU's speed for
 * ordinary code), then 100,000 calls of each kind the sentry answers from the image. Prints one
 * JSON object, each value the ticks of 100,000 operations, so ledgerbook can record it
 * (measurements/belljar/step-4a/calls.toml). The image is ws-100000: d0000/f000.txt exists. */
#include "sys.h"

static inline u64 ticks(void) {
    u64 v;
    __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v));
    return v;
}

static char buf[256];
static char st[128];

static int reported;

/* One field of the JSON object: "name": ticks. */
static void report(const char *what, u64 ticks_taken) {
    put(reported++ ? ",\"" : "{\"");
    put(what);
    put("\":"); put_u64(ticks_taken);
}

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    const int n = 100000;

    u64 x = 88172645463325252ul, acc = 0;
    u64 a = ticks();
    __asm__ volatile("" ::: "memory");
    for (u64 i = 0; i < 100000000ul; i++) {
        x ^= x << 13; x ^= x >> 7; x ^= x << 17;
        acc += x;
    }
    __asm__ volatile("" : : "r"(acc) : "memory");
    report("compute_100m", ticks() - a);

    static const char *probes[] = {"d0000", "d0000/f000.txt", "nothing.txt"};
    static const char *names[] = {"open_close_folder", "open_close_two_names", "open_missing"};
    for (int p = 0; p < 3; p++) {
        u64 b = ticks();
        for (int i = 0; i < n; i++) {
            i64 f = xopen(AT_FDCWD, probes[p], O_RDONLY);
            if (f >= 0) xclose(f);
        }
        report(names[p], ticks() - b);
    }
    {
        u64 b = ticks();
        for (int i = 0; i < n; i++) xclose(100000);
        report("null_call", ticks() - b);
        i64 dir = xopen(AT_FDCWD, "d0000", O_DIRECTORY);
        b = ticks();
        for (int i = 0; i < n; i++) {
            i64 f = xopen(dir, "f000.txt", O_RDONLY);
            if (f >= 0) xclose(f);
        }
        report("open_close_in_folder", ticks() - b);
        static char dents[8192];
        b = ticks();
        for (int i = 0; i < 1000; i++) {
            i64 d = xopen(AT_FDCWD, "d0000", O_DIRECTORY);
            while (xgetdents(d, dents, sizeof dents) > 0) {}
            xclose(d);
        }
        report("list_100_x1000", ticks() - b);
        xclose(dir);
    }
    i64 fd = xopen(AT_FDCWD, "d0000/f000.txt", O_RDONLY);
    u64 c = ticks();
    for (int i = 0; i < n; i++) {
        sc(SYS_read, fd, (i64)buf, 64, 0, 0, 0);
        sc(62 /* lseek */, fd, 0, 0, 0, 0, 0);
    }
    report("read_and_seek", ticks() - c);
    c = ticks();
    for (int i = 0; i < n; i++) sc(80 /* fstat */, fd, (i64)st, 0, 0, 0, 0);
    report("fstat", ticks() - c);
    xclose(fd);
    put("}\n");
}
