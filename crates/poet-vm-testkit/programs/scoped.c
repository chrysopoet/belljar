/* A private child inherits a read descriptor and the parent's restrictions. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc;
    (void)argv;
    i64 fd = xopen(AT_FDCWD, "/work/input", O_RDONLY);
    if (fd < 3) xexit(1);
    i64 child = sc(220, 17, 0, 0, 0, 0, 0); /* clone(SIGCHLD) */
    if (child < 0) xexit(2);
    if (!child) {
        char c;
        if (xread(fd, &c, 1) != 1 || c != 'a') xexit(3);
        if (xwrite(fd, "x", 1) != -13) xexit(4);
        if (xopen(AT_FDCWD, "/work/other", O_RDONLY) != -13) xexit(5);
        if (xopen(AT_FDCWD, "/work/input", 1) != -13) xexit(6);
        if (sc(437, AT_FDCWD, (i64)"/work/other", 0, 0, 0, 0) != -13) xexit(7);
        if (sc(23, fd, 0, 0, 0, 0, 0) != -13) xexit(8); /* dup */
        if (sc(278, (i64)&c, 1, 0, 0, 0, 0) != -13) xexit(9);
        if (sc(113, 0, 0, 0, 0, 0, 0) != -13) xexit(10);
        xexit(0);
    }
    int status = -1;
    if (sc(260, child, (i64)&status, 0, 0, 0, 0) != child) xexit(11);
    if (status) xexit(status >> 8 ? status >> 8 : 12);
    put("child ok");
    xexit(0);
}
