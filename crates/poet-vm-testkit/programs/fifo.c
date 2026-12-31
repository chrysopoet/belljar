/* A FIFO made in the world's layer and opened at its path by two processes, as `fifo(7)` says:
   an open to read waits for a writer and one to write for a reader; `O_NONBLOCK` to write with no
   reader is ENXIO, to read goes on; `O_RDWR` never waits; a reader sees the end once the writers
   close. Each check prints its name and `ok` or `FAIL`; the exit status is the number that failed. */
#include "sys.h"

#define SYS_clone 220

#define SYS_mknodat 33
#define SYS_unlinkat 35
#define SYS_wait4 260
#define SIGCHLD 17
#define CLONE_CHILD_CLEARTID 0x00200000
#define CLONE_CHILD_SETTID 0x01000000
#define O_WRONLY 1
#define O_RDWR 2
#define O_NONBLOCK 04000
#define ENXIO 6
#define EAGAIN 11

static int failed;
static volatile int ctid;

static void check(const char *name, int ok) {
    put(name);
    put(ok ? " ok\n" : " FAIL\n");
    if (!ok) failed++;
}

static i64 fork(void) {
    return sc(SYS_clone, CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD, 0, 0, 0, (i64)&ctid, 0);
}

static int reap(i64 pid) {
    int status = -1;
    if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) return 256;
    return (status >> 8) & 0xff;
}

static int same(const char *a, const char *b, u64 n) {
    for (u64 i = 0; i < n; i++) if (a[i] != b[i]) return 0;
    return 1;
}

/* Reads `fd` to its end into `buf`, `cap` at most; gives the bytes read, or the error. */
static i64 read_all(i64 fd, char *buf, u64 cap) {
    u64 got = 0;
    for (;;) {
        i64 n = xread(fd, buf + got, cap - got);
        if (n < 0) return n;
        if (n == 0) return (i64)got;
        got += (u64)n;
    }
}

void c_main(i64 argc, char **argv) {
    (void)argc;
    (void)argv;
    static char buf[64];
    const char *path = "fifo";
    check("mkfifo", sc(SYS_mknodat, AT_FDCWD, (i64)path, 010644, 0, 0, 0) == 0);
    check("write with no reader is ENXIO", xopen(AT_FDCWD, path, O_WRONLY | O_NONBLOCK) == -ENXIO);

    /* The child writes; the parent's open to read waits for it, then reads to the end. */
    i64 pid = fork();
    if (pid == 0) {
        i64 fd = xopen(AT_FDCWD, path, O_WRONLY);
        if (fd < 0) xexit(1);
        if (xwrite((int)fd, "hello ", 6) != 6) xexit(2);
        if (xwrite((int)fd, "fifo", 4) != 4) xexit(3);
        xclose(fd);
        xexit(0);
    }
    i64 rd = xopen(AT_FDCWD, path, O_RDONLY);
    check("open to read waits for the writer", rd >= 0);
    i64 n = read_all(rd, buf, sizeof buf);
    check("reads what the writer wrote, then the end", n == 10 && same(buf, "hello fifo", 10));
    xclose(rd);
    check("the writer ends well", reap(pid) == 0);

    /* The parent writes; its open to write waits for the child's open to read. */
    pid = fork();
    if (pid == 0) {
        i64 fd = xopen(AT_FDCWD, path, O_RDONLY);
        if (fd < 0) xexit(1);
        i64 got = read_all(fd, buf, sizeof buf);
        xclose(fd);
        xexit(got == 5 && same(buf, "back!", 5) ? 0 : 2);
    }
    i64 wr = xopen(AT_FDCWD, path, O_WRONLY);
    check("open to write waits for the reader", wr >= 0);
    check("writes", xwrite((int)wr, "back!", 5) == 5);
    xclose(wr);
    check("the reader read it all", reap(pid) == 0);

    /* O_NONBLOCK to read goes on with no writer; a read is the end, as no writer is open. */
    i64 nb = xopen(AT_FDCWD, path, O_RDONLY | O_NONBLOCK);
    check("open to read without waiting", nb >= 0);
    check("read with no writer is the end", xread(nb, buf, sizeof buf) == 0);
    i64 w2 = xopen(AT_FDCWD, path, O_WRONLY | O_NONBLOCK);
    check("open to write with a reader", w2 >= 0);
    check("read with a writer and nothing written is EAGAIN", xread(nb, buf, sizeof buf) == -EAGAIN);
    check("write to the reader", xwrite((int)w2, "nb", 2) == 2);
    check("the reader reads it", xread(nb, buf, sizeof buf) == 2 && same(buf, "nb", 2));
    xclose(w2);
    xclose(nb);

    /* O_RDWR is both ends: it never waits, and reads what it wrote. */
    i64 rw = xopen(AT_FDCWD, path, O_RDWR);
    check("open both ends", rw >= 0);
    check("write to itself", xwrite((int)rw, "rw", 2) == 2);
    check("read it back", xread(rw, buf, sizeof buf) == 2 && same(buf, "rw", 2));
    xclose(rw);

    check("unlink", sc(SYS_unlinkat, AT_FDCWD, (i64)path, 0, 0, 0, 0) == 0);
    xexit(failed);
}
