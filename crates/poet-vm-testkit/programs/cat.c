/* Writes the file named by its first argument to standard output. */
#include "sys.h"

static char buf[4096];

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    i64 fd = xopen(AT_FDCWD, argv[1], O_RDONLY);
    if (fd < 0) xexit(1);
    for (;;) {
        i64 got = xread(fd, buf, sizeof buf);
        if (got <= 0) break;
        xwrite(1, buf, (u64)got);
    }
    xclose(fd);
}
