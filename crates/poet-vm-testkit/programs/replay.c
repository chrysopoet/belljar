/* One decimal seed selects the file byte, page offset and signal. */
#include "sys.h"

static void result(const char *key, i64 value) {
    put(key);
    put("=");
    if (value < 0) put("-");
    put_u64(value < 0 ? (u64)-value : (u64)value);
    put("\n");
}

void c_main(i64 argc, char **argv) {
    if (argc != 2 || slen(argv[1]) != 1) xexit(2);
    char seed = argv[1][0];
    if (seed < '0' || seed > '9') xexit(2);
    result("seed", seed - '0');
    result("before", xopen(AT_FDCWD, "item", O_RDONLY));
    i64 fd = sc(SYS_openat, AT_FDCWD, (i64)"item", 0100 | 0200 | 2, 0600, 0, 0);
    result("created", fd >= 0);
    if (fd < 0) xexit(3);
    result("write", xwrite(fd, &seed, 1));
    result("close", xclose(fd));
    char value = 0;
    result("closed", xread(fd, &value, 1));
    fd = xopen(AT_FDCWD, "item", O_RDONLY);
    result("read", xread(fd, &value, 1));
    result("byte", value);
    xclose(fd);
    result("denied", xopen(AT_FDCWD, "protected", 1));
    i64 pid = sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
    result("process", pid > 0 && pid == sc(SYS_getpid, 0, 0, 0, 0, 0, 0));
    i64 addr = xmmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (addr < 0) xexit(4);
    volatile char *page = (volatile char *)addr;
    result("zero", page[(int)seed]);
    page[(int)seed] = seed;
    result("mapped", page[(int)seed]);
    result("unmap", xmunmap((void *)addr, 4096));
    u64 mask = 1UL << ((seed & 1) ? 9 : 11), saved = 0, seen = 0;
    result("block", sc(135, 0, (i64)&mask, (i64)&saved, 8, 0, 0));
    result("restore", sc(135, 2, (i64)&saved, (i64)&seen, 8, 0, 0));
    result("masked", (seen & mask) == mask);
    i64 a[2], b[2];
    if (sc(113, 1, (i64)a, 0, 0, 0, 0) || sc(113, 1, (i64)b, 0, 0, 0, 0)) xexit(5);
    result("ordered", b[0] > a[0] || (b[0] == a[0] && b[1] >= a[1]));
    int word = seed;
    result("futex", sc(98, (i64)&word, 0, seed + 1, 0, 0, 0));
}
