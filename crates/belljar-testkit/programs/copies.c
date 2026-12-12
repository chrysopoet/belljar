/* The sentry's copies at every alignment and length (ADR 0082).
 *   copies read FILE  reads FILE, whose byte i is i * 7 % 253, from 16 offsets into 16 offsets of
 *                     a buffer, at lengths around 8, 64 and 4096, and checks every byte and the
 *                     64 bytes on each side, which the copy must leave alone.
 *   copies fork       fills 4 MiB, every byte, then forks: the child writes a byte of the second
 *                     block and the parent one of the first while the other still runs, so each
 *                     write copies a whole block; each side checks every byte of the 4 MiB.
 *   copies threads M  M rounds with a second thread alive, so the sentry takes its lock and copies
 *                     after it (ADR 0083): 8 MiB filled, a fork, the child's two threads write the
 *                     same 4 blocks at once while the parent writes them too; each side checks
 *                     every byte. The 8 MiB is unmapped each round.
 * Prints {"copies":N}. Exits 1 if a call fails, 3 for a wrong byte, 4 for a byte beside a copy that
 * changed, 5 for a short read, 6 for a wrong byte after a fork's copy, 7 if the child failed. */
#include "clone.h"

#define SYS_lseek 62
#define SYS_pipe2 59
#define SYS_wait4 260
#define SIGCHLD 17
#define BLOCK (2UL << 20)
#define GUARD 64
#define MAX_LEN 16397

static const u64 lens[] = {0, 1, 7, 8, 9, 15, 16, 17, 63, 64, 65, 127, 128, 129, 200, 4095, 4096, 4097, MAX_LEN};
static unsigned char buf[GUARD + 16 + MAX_LEN + GUARD] __attribute__((aligned(64)));
static u64 copies;

static void done(void) {
    char line[48] = "{\"copies\":";
    int at = 10;
    char digits[24];
    int n = 0;
    u64 v = copies;
    do digits[n++] = (char)('0' + v % 10), v /= 10; while (v);
    while (n) line[at++] = digits[--n];
    line[at++] = '}';
    line[at++] = '\n';
    xwrite(1, line, (u64)at);
}

static void read_mode(const char *path) {
    i64 fd = xopen(AT_FDCWD, path, O_RDONLY);
    if (fd < 0) xexit(1);
    for (u64 so = 0; so < 16; so++) {
        for (u64 d = 0; d < 16; d++) {
            for (u64 k = 0; k < sizeof lens / sizeof lens[0]; k++) {
                u64 len = lens[k];
                u64 end = GUARD + d + len + GUARD;
                for (u64 i = 0; i < end; i++) buf[i] = 0xEE;
                if (sc(SYS_lseek, fd, (i64)so, 0, 0, 0, 0) != (i64)so) xexit(1);
                i64 got = xread(fd, buf + GUARD + d, len);
                if (got < 0) xexit(1);
                if ((u64)got != len) xexit(5);
                for (u64 i = 0; i < len; i++)
                    if (buf[GUARD + d + i] != (unsigned char)((so + i) * 7 % 253)) xexit(3);
                for (u64 i = 0; i < GUARD + d; i++) if (buf[i] != 0xEE) xexit(4);
                for (u64 i = GUARD + d + len; i < end; i++) if (buf[i] != 0xEE) xexit(4);
                copies++;
            }
        }
    }
    xclose(fd);
}

static unsigned char *big;
static volatile int ctid;

static int holds(u64 skip, unsigned char at_skip) {
    for (u64 i = 0; i < 2 * BLOCK; i++) {
        unsigned char want = i == skip ? at_skip : (unsigned char)((i * 13 + 5) % 251);
        if (big[i] != want) return 0;
    }
    return 1;
}

static void fork_mode(void) {
    i64 p = xmmap(2 * BLOCK, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (p < 0 && p > -4096) xexit(1);
    big = (unsigned char *)p;
    for (u64 i = 0; i < 2 * BLOCK; i++) big[i] = (unsigned char)((i * 13 + 5) % 251);
    int go[2];
    if (sc(SYS_pipe2, (i64)go, 0, 0, 0, 0, 0) != 0) xexit(1);
    /* glibc's fork: no stack of its own, its ID word set and cleared. */
    i64 pid = sc(SYS_clone, 0x01000000 | 0x00200000 | SIGCHLD, 0, 0, 0, (i64)&ctid, 0);
    if (pid < 0) xexit(1);
    if (pid == 0) {
        big[BLOCK + 3] = 0x5A;
        if (!holds(BLOCK + 3, 0x5A)) xexit(6);
        char b;
        if (xread(go[0], &b, 1) != 1) xexit(1);
        xexit(0);
    }
    big[5] = 0xA5;
    if (!holds(5, 0xA5)) xexit(6);
    char b = 'x';
    if (xwrite(go[1], &b, 1) != 1) xexit(1);
    int status = -1;
    if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) xexit(1);
    if (((status >> 8) & 0xff) != 0) xexit(7);
    copies = 2;
}

#define BLOCKS 4
static volatile int stop;
static u64 round;

static unsigned char fill(u64 i) { return (unsigned char)((i * 13 + 5 + round) % 251); }

/* Every byte of the 8 MiB: the fill, except the bytes at `offs` of each block, which are `vals`. */
static int holds_all(const u64 *offs, const unsigned char *vals, int n) {
    for (u64 i = 0; i < BLOCKS * BLOCK; i++) {
        unsigned char want = fill(i);
        for (int k = 0; k < n; k++) if (i % BLOCK == offs[k]) want = vals[k];
        if (big[i] != want) return 0;
    }
    return 1;
}

static void idle(struct thread *t) {
    (void)t;
    while (!stop) futex(&stop, FUTEX_WAIT, 0);
}

static void write_7(struct thread *t) {
    (void)t;
    for (u64 b = 0; b < BLOCKS; b++) big[b * BLOCK + 7] = 0x11;
}

static void threads_mode(u64 rounds) {
    if (spawn(0, idle) <= 0) xexit(1);
    for (round = 0; round < rounds; round++) {
        i64 p = xmmap(BLOCKS * BLOCK, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0 && p > -4096) xexit(1);
        big = (unsigned char *)p;
        for (u64 i = 0; i < BLOCKS * BLOCK; i++) big[i] = fill(i);
        int go[2];
        if (sc(SYS_pipe2, (i64)go, 0, 0, 0, 0, 0) != 0) xexit(1);
        i64 pid = sc(SYS_clone, 0x01000000 | 0x00200000 | SIGCHLD, 0, 0, 0, (i64)&ctid, 0);
        if (pid < 0) xexit(1);
        if (pid == 0) {
            if (spawn(1, write_7) <= 0) xexit(1);
            for (u64 b = 0; b < BLOCKS; b++) big[b * BLOCK + 9] = 0x22;
            join(1);
            static const u64 offs[] = {7, 9};
            static const unsigned char vals[] = {0x11, 0x22};
            if (!holds_all(offs, vals, 2)) xexit(6);
            char b;
            if (xread(go[0], &b, 1) != 1) xexit(1);
            xexit(0);
        }
        for (u64 b = 0; b < BLOCKS; b++) big[b * BLOCK + 3] = 0x33;
        static const u64 offs[] = {3};
        static const unsigned char vals[] = {0x33};
        if (!holds_all(offs, vals, 1)) xexit(6);
        char b = 'x';
        if (xwrite(go[1], &b, 1) != 1) xexit(1);
        int status = -1;
        if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) xexit(1);
        if (((status >> 8) & 0xff) != 0) xexit(7);
        xclose(go[0]);
        xclose(go[1]);
        if (xmunmap(big, BLOCKS * BLOCK) != 0) xexit(1);
        copies++;
    }
    stop = 1;
    futex(&stop, FUTEX_WAKE, 1);
    join(0);
}

void c_main(i64 argc, char **argv) {
    if (argc >= 3 && argv[1][0] == 'r') read_mode(argv[2]);
    else if (argc >= 2 && argv[1][0] == 'f') fork_mode();
    else if (argc >= 3 && argv[1][0] == 't') {
        u64 n = 0;
        for (const char *c = argv[2]; *c >= '0' && *c <= '9'; c++) n = n * 10 + (u64)(*c - '0');
        threads_mode(n);
    } else xexit(2);
    done();
    xexit(0);
}
