/* Writes a small tree in the world's layer: a folder, files, a rename, a symlink, a FIFO and a
 * socket node, a removal, and an image file changed in place. Each check prints its name and `ok` or `FAIL`; the
 * exit status is the number that failed. An optional path names a second file to patch
 * without truncating its remaining pages. */
#include "sys.h"

#define SYS_mknodat 33
#define SYS_mkdirat 34
#define SYS_unlinkat 35
#define SYS_symlinkat 36
#define SYS_renameat 38
#define SYS_ftruncate 46
#define SYS_readlinkat 78
#define O_WRONLY 1
#define O_RDWR 2
#define O_CREAT 0100
#define O_TRUNC 01000
#define O_APPEND 02000
#define AT_REMOVEDIR 0x200

static int failed;
static char buf[256];

static void check(const char *name, int ok) {
    put(name);
    put(ok ? " ok\n" : " FAIL\n");
    if (!ok) failed++;
}

static int same(const char *a, const char *b, u64 n) {
    for (u64 i = 0; i < n; i++) if (a[i] != b[i]) return 0;
    return 1;
}

static i64 slurp(const char *path) {
    i64 fd = xopen(AT_FDCWD, path, O_RDONLY);
    if (fd < 0) return fd;
    i64 n = xread(fd, buf, sizeof buf);
    xclose(fd);
    return n;
}

void c_main(i64 argc, char **argv) {
    if (argc == 2) {
        i64 file = xopen(AT_FDCWD, argv[1], O_RDWR);
        check("second file changed", file >= 3 && xwrite(file, "PATCH", 5) == 5);
        if (file >= 3) xclose(file);
    }
    check("mkdir", sc(SYS_mkdirat, AT_FDCWD, (i64)"out", 0755, 0, 0, 0) == 0);
    i64 fd = sc(SYS_openat, AT_FDCWD, (i64)"out/hello.txt", O_CREAT | O_WRONLY | O_TRUNC, 0644, 0, 0);
    check("create", fd >= 3);
    check("write", xwrite(fd, "hello, layer\n", 13) == 13);
    xclose(fd);
    fd = sc(SYS_openat, AT_FDCWD, (i64)"out/hello.txt", O_WRONLY | O_APPEND, 0, 0, 0);
    check("append", xwrite(fd, "again\n", 6) == 6);
    xclose(fd);
    check("read back", slurp("out/hello.txt") == 19 && same(buf, "hello, layer\nagain\n", 19));
    check("rename", sc(SYS_renameat, AT_FDCWD, (i64)"out/hello.txt", AT_FDCWD, (i64)"out/greeting.txt", 0, 0) == 0);
    check("old name gone", slurp("out/hello.txt") < 0);
    check("symlink", sc(SYS_symlinkat, (i64)"/out/greeting.txt", AT_FDCWD, (i64)"link", 0, 0, 0) == 0);
    check("through the link", slurp("link") == 19);
    check("readlink", sc(SYS_readlinkat, AT_FDCWD, (i64)"link", (i64)buf, sizeof buf, 0, 0) == 17);
    fd = sc(SYS_openat, AT_FDCWD, (i64)"README.md", O_RDWR, 0, 0, 0);
    check("image file opened to write", fd >= 3);
    check("image file changed", xwrite(fd, "HELLO", 5) == 5);
    check("image file truncated", sc(SYS_ftruncate, fd, 5, 0, 0, 0, 0) == 0);
    xclose(fd);
    check("image file reads the change", slurp("README.md") == 5 && same(buf, "HELLO", 5));
    fd = sc(SYS_openat, AT_FDCWD, (i64)"out/tmp", O_CREAT | O_WRONLY, 0600, 0, 0);
    xclose(fd);
    check("unlink", sc(SYS_unlinkat, AT_FDCWD, (i64)"out/tmp", 0, 0, 0, 0) == 0);
    check("fifo", sc(SYS_mknodat, AT_FDCWD, (i64)"out/pipe", 010640, 0, 0, 0) == 0);
    check("socket node", sc(SYS_mknodat, AT_FDCWD, (i64)"out/sock", 0140755, 0, 0, 0) == 0);
    check("rmdir refuses a full folder", sc(SYS_unlinkat, AT_FDCWD, (i64)"out", AT_REMOVEDIR, 0, 0, 0) == -39);
    xexit(failed);
}
