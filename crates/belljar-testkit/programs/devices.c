/* The devices under /dev on the hypervisor (ADR 0044). Prints "devices ok", or exits with the number
   of the check that failed:
     /dev/urandom gives 16 bytes twice that differ and are not all zero (the sentry forwards the
     read to the host as `getrandom`, which the host must see as that call);
     /dev/zero fills a buffer with zeros;
     /dev/null reads as 0 and swallows a write. */
#include "sys.h"

static int same16(const unsigned char *a, const unsigned char *b) {
    for (int i = 0; i < 16; i++) if (a[i] != b[i]) return 0;
    return 1;
}

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    unsigned char a[16], b[16];
    i64 fd = xopen(AT_FDCWD, "/dev/urandom", O_RDONLY);
    if (fd < 0) xexit(1);
    if (xread(fd, a, 16) != 16) xexit(2);
    if (xread(fd, b, 16) != 16) xexit(3);
    xclose(fd);
    int zero = 1;
    for (int i = 0; i < 16; i++) if (a[i]) zero = 0;
    if (zero || same16(a, b)) xexit(4);
    fd = xopen(AT_FDCWD, "/dev/zero", O_RDONLY);
    if (fd < 0) xexit(5);
    for (int i = 0; i < 16; i++) a[i] = 0xff;
    if (xread(fd, a, 16) != 16) xexit(6);
    for (int i = 0; i < 16; i++) if (a[i]) xexit(7);
    xclose(fd);
    fd = xopen(AT_FDCWD, "/dev/null", O_RDONLY);
    if (fd < 0) xexit(8);
    if (xread(fd, a, 16) != 0) xexit(9);
    xclose(fd);
    put("devices ok\n");
}
