/* Reads every file under the working directory twice, by mapping it or by reading it, and prints
 * one JSON line with the ticks of each pass: `map_files [map|read] [serial|parallel]`.
 * With a second argument, fork a second reader. Print the child's line first.
 * Each pass touches every 8-byte word of every file, so both ways read the same bytes. With `map`,
 * each file is mapped read-only whole and unmapped after; with `read`, it is read into one
 * buffer of 1 MiB, so the copy's memory is that buffer. Exits 1 if a call fails. */
#include "sys.h"

#define SYS_fstat 80
#define SYS_clone 220
#define SYS_wait4 260
#define SIGCHLD 17
#define CHUNK (1u << 20)

struct dirent64 {
    u64 ino;
    i64 off;
    unsigned short reclen;
    unsigned char type;
    char name[];
};

static int map_mode = 1;
static u64 files, bytes, sum;
static u64 chunk64[CHUNK / 8];

static void fail(void) { put("{\"failed\":true}\n"); xexit(1); }

static void words(const u64 *w, u64 n) {
    for (u64 i = 0; i + 8 <= n; i += 8) sum = sum * 1000003ul + w[i / 8];
}

static void one(i64 fd) {
    u64 st[16];
    if (sc(SYS_fstat, fd, (i64)st, 0, 0, 0, 0) < 0) fail();
    u64 size = st[6];
    if (size == 0) return;
    if (map_mode) {
        i64 at = sc(SYS_mmap, 0, (i64)size, PROT_READ, MAP_PRIVATE, fd, 0);
        if (at < 0) fail();
        words((const u64 *)at, size);
        if (xmunmap((void *)at, size) != 0) fail();
    } else {
        for (;;) {
            i64 got = xread(fd, chunk64, CHUNK);
            if (got < 0) fail();
            if (got == 0) break;
            words(chunk64, (u64)got);
        }
    }
    bytes += size;
    files++;
}

static void walk(i64 dir, int depth) {
    if (depth > 60) return;
    char dents[8192];
    for (;;) {
        i64 n = xgetdents(dir, dents, sizeof dents);
        if (n < 0) fail();
        if (n == 0) break;
        for (i64 at = 0; at < n;) {
            struct dirent64 *d = (struct dirent64 *)(dents + at);
            at += d->reclen;
            const char *name = d->name;
            if (name[0] == '.' && (name[1] == 0 || (name[1] == '.' && name[2] == 0))) continue;
            i64 fd = xopen(dir, name, O_RDONLY);
            if (fd < 0) fail();
            if (d->type == 4) walk(fd, depth + 1);
            else if (d->type == 8) one(fd);
            xclose(fd);
        }
    }
}

static u64 pass(void) {
    files = bytes = sum = 0;
    u64 t0 = guest_ticks();
    i64 root = xopen(AT_FDCWD, ".", O_DIRECTORY);
    if (root < 0) fail();
    walk(root, 0);
    xclose(root);
    return guest_ticks() - t0;
}

static void reap(i64 child) {
    int status = -1;
    if (sc(SYS_wait4, child, (i64)&status, 0, 0, 0, 0) != child || status != 0) fail();
}

void c_main(i64 argc, char **argv) {
    if (argc > 1 && argv[1][0] == 'r') map_mode = 0;
    i64 child = 0;
    if (argc > 2) {
        if (argv[2][0] != 's' && argv[2][0] != 'p') fail();
        child = sc(SYS_clone, SIGCHLD, 0, 0, 0, 0, 0);
        if (child < 0) fail();
        if (child && argv[2][0] == 's') reap(child);
    }
    u64 first = pass();
    u64 first_files = files, first_bytes = bytes, first_sum = sum;
    u64 warm = pass();
    if (files != first_files || bytes != first_bytes || sum != first_sum) fail();
    if (child && argv[2][0] == 'p') reap(child);
    put("{\"mode\":\""); put(map_mode ? "map" : "read");
    put("\",\"files\":"); put_u64(files);
    put(",\"bytes\":"); put_u64(bytes);
    put(",\"sum\":"); put_u64(sum);
    put(",\"first_ticks\":"); put_u64(first);
    put(",\"warm_ticks\":"); put_u64(warm);
    put(",\"frequency_hz\":"); put_u64(guest_ticks_per_second());
    put("}\n");
    xexit(0);
}
