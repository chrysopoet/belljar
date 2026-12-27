/* A terminal the caller gives (ADR hku3). The first argument is the case:

     attrs    prints "tty" when `TCGETS` answers on descriptor 0, "chr" when `fstat` says it is a
              character device, its rows and columns, "isig icanon echo" for those of its flags
              that are set, then sets it raw (no `ICANON`, no `ECHO`), reads it back and prints
              the flags again, reads it with `TCGETS2` and prints "speed N", sets `ECHO` again
              with `TCSETS2` and prints the flags, then "pgrp N" for its foreground group
     spin     waits for SIGINT without making a call
     signal   with handlers for `SIGINT` and `SIGWINCH` without `SA_RESTART`, prints "ready", then
              reads descriptor 0: a signal makes the read `EINTR`, and it prints "int" or "winch"
              with the window's size then, and reads again until a byte comes, which it prints

     name     finds the terminal's name as glibc's `ttyname` does: reads the link
              `/proc/self/fd/0`, and prints it when `stat` of it gives the device, inode and
              device number `fstat` of descriptor 0 gives; then opens `/dev/tty`, prints "dev tty"
              when `TCGETS` answers on it, and closes it

   The exit status is 0, or the number of the check that failed. */
#include "sys.h"

#define SYS_ioctl 29
#define SYS_fstat 80
#define SYS_newfstatat 79
#define SYS_readlinkat 78
#define O_RDWR 2
#define SYS_rt_sigaction 134
#define TCGETS 0x5401
#define TCSETS 0x5402
#define TCGETS2 0x802c542aUL
#define TCSETS2 0x402c542bUL
#define TIOCGPGRP 0x540f
#define TIOCGWINSZ 0x5413
#define S_IFMT 0170000
#define S_IFCHR 0020000
#define ISIG 01
#define ICANON 02
#define ECHO 010
#define SIGINT 2
#define SIGWINCH 28
#define EINTR 4

struct termios {
    unsigned int iflag, oflag, cflag, lflag;
    unsigned char line, cc[19];
};

struct termios2 {
    struct termios t;
    unsigned int ispeed, ospeed;
};

struct winsize {
    unsigned short rows, cols, x, y;
};

struct sa {
    u64 handler, flags, restorer, mask;
};

static volatile int last;

static void on_signal(int sig) { last = sig; }

static void flags(const struct termios *t) {
    if (t->lflag & ISIG) put(" isig");
    if (t->lflag & ICANON) put(" icanon");
    if (t->lflag & ECHO) put(" echo");
    put("\n");
}

static void size(void) {
    struct winsize w;
    if (sc(SYS_ioctl, 0, TIOCGWINSZ, (i64)&w, 0, 0, 0) != 0) xexit(12);
    put_u64(w.rows);
    put(" ");
    put_u64(w.cols);
    put("\n");
}

static void attrs(void) {
    struct termios t;
    u64 st[16];
    int pgrp = 0;
    if (sc(SYS_ioctl, 0, TCGETS, (i64)&t, 0, 0, 0) != 0) xexit(10);
    put("tty\n");
    if (sc(SYS_fstat, 0, (i64)st, 0, 0, 0, 0) != 0) xexit(11);
    if ((((unsigned int *)st)[4] & S_IFMT) == S_IFCHR) put("chr\n");
    size();
    put("flags");
    flags(&t);
    t.lflag &= ~(ICANON | ECHO);
    if (sc(SYS_ioctl, 0, TCSETS, (i64)&t, 0, 0, 0) != 0) xexit(13);
    struct termios back;
    if (sc(SYS_ioctl, 0, TCGETS, (i64)&back, 0, 0, 0) != 0) xexit(14);
    put("raw");
    flags(&back);
    struct termios2 t2;
    if (sc(SYS_ioctl, 0, TCGETS2, (i64)&t2, 0, 0, 0) != 0) xexit(16);
    if (t2.t.lflag != back.lflag) xexit(17);
    put("speed ");
    put_u64(t2.ospeed);
    put("\n");
    t2.t.lflag |= ECHO;
    if (sc(SYS_ioctl, 0, TCSETS2, (i64)&t2, 0, 0, 0) != 0) xexit(18);
    if (sc(SYS_ioctl, 0, TCGETS, (i64)&back, 0, 0, 0) != 0) xexit(19);
    put("set2");
    flags(&back);
    if (sc(SYS_ioctl, 0, TIOCGPGRP, (i64)&pgrp, 0, 0, 0) != 0) xexit(15);
    put("pgrp ");
    put_u64(pgrp);
    put("\n");
}

static void signal_case(void) {
    struct sa a = {(u64)on_signal, 0, 0, 0};
    if (sc(SYS_rt_sigaction, SIGINT, (i64)&a, 0, 8, 0, 0) != 0) xexit(20);
    if (sc(SYS_rt_sigaction, SIGWINCH, (i64)&a, 0, 8, 0, 0) != 0) xexit(21);
    put("ready\n");
    for (;;) {
        char c;
        i64 r = xread(0, &c, 1);
        if (r == -EINTR) {
            if (last == SIGINT) put("int\n");
            if (last == SIGWINCH) {
                put("winch ");
                size();
            }
            last = 0;
            continue;
        }
        if (r != 1) xexit(22);
        put("byte ");
        xwrite(1, &c, 1);
        put("\n");
        return;
    }
}

static void name(void) {
    char path[64];
    u64 by_fd[16], by_name[16];
    struct termios t;
    i64 n = sc(SYS_readlinkat, AT_FDCWD, (i64) "/proc/self/fd/0", (i64)path, sizeof path - 1, 0, 0);
    if (n <= 0) xexit(30);
    path[n] = 0;
    if (sc(SYS_fstat, 0, (i64)by_fd, 0, 0, 0, 0) != 0) xexit(31);
    if (sc(SYS_newfstatat, AT_FDCWD, (i64)path, (i64)by_name, 0, 0, 0) != 0) xexit(32);
    /* st_dev, st_ino, then st_rdev. */
    if (by_fd[0] != by_name[0] || by_fd[1] != by_name[1] || by_fd[4] != by_name[4]) xexit(33);
    put(path);
    put("\n");
    i64 fd = xopen(AT_FDCWD, "/dev/tty", O_RDWR);
    if (fd < 0) xexit(34);
    if (sc(SYS_ioctl, fd, TCGETS, (i64)&t, 0, 0, 0) != 0) xexit(35);
    put("dev tty\n");
    xclose(fd);
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    if (same(argv[1], "attrs")) attrs();
    else if (same(argv[1], "signal")) signal_case();
    else if (same(argv[1], "spin")) {
        struct sa a = {(u64)on_signal, 0, 0, 0};
        if (sc(SYS_rt_sigaction, SIGINT, (i64)&a, 0, 8, 0, 0) != 0) xexit(40);
        put("ready\n");
        while (last != SIGINT) {}
    }
    else if (same(argv[1], "name")) name();
    else xexit(3);
    xexit(0);
}
