/* Makes a socket of the family named by its first argument, of type SOCK_STREAM, and prints the
   result of `socket` as {"result":N}. The result is the descriptor, or the error it gives. */
#include "sys.h"

#define SYS_socket 198

static void put_signed(i64 v) {
    char buf[24];
    int n = 0;
    u64 mag = v < 0 ? (u64)(-v) : (u64)v;
    do { buf[n++] = (char)('0' + mag % 10); mag /= 10; } while (mag);
    if (v < 0) xwrite(1, "-", 1);
    while (n) xwrite(1, &buf[--n], 1);
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    i64 domain = 0;
    for (const char *p = argv[1]; *p >= '0' && *p <= '9'; p++) domain = domain * 10 + (*p - '0');
    i64 result = sc(SYS_socket, domain, 1 /* SOCK_STREAM */, 0, 0, 0, 0);
    xwrite(1, "{\"result\":", 10);
    put_signed(result);
    xwrite(1, "}\n", 2);
}
