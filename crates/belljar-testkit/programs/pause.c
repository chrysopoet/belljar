/* A world to clone: `pause MIB` maps MIB MiB and fills every 4 KiB page with the pattern 1,
   prints `ready MIB`, and reads its standard input, where a snapshot keeps it. Then it obeys the
   input, a word at a time:
     r      prints `sum=N`, a checksum of the whole memory (one word in each page)
     f      prints the first 64 bytes at most of README.md in the mounted image
     w K    writes the pattern 2 into the first K MiB
     s MS   sleeps MS milliseconds, so a measurement can read the process's footprint
     t      prints the guest's ticks since its counter started, as `ticks=N`
   and ends with status 0 at the end of its input, printing `read N` with the input's length.
   `pause MIB thread` first starts a thread that sleeps forever, so two threads run where the
   program waits. */
#include "clone.h"

static void sleeper(struct thread *t) {
    (void)t;
    for (;;) {
        i64 ts[2] = {1, 0};
        sc(SYS_nanosleep, (i64)ts, 0, 0, 0, 0, 0);
    }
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
    /* Keep a writable descriptor and its offset across the wait. */
    i64 file = -1;
    if (argc > 2 && argv[2][0] == 'l') {
        file = xopen(AT_FDCWD, "README.md", 2 /* O_RDWR */);
        if (file < 0 || xwrite(file, "A", 1) != 1) xexit(6);
    }
    if (argc > 2 && argv[2][0] == 't' && spawn(0, sleeper) <= 0) xexit(3);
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
