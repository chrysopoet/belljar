/* Reads every file under the working directory, the whole of each, and prints what it read.
 * Walks by listing each folder and opens each file by its name in its folder.
 *
 * Arguments: the passes (default 1), then a part of the walk, so a measurement can take the walk
 * apart (measurements/belljar/step-4a/parts.toml): 0 the whole walk (the default), 1 one read of
 * each file and no read at its end, 2 each file opened and closed and not read, 3 the folders
 * only, listed and opened, and no file opened. */
#include "sys.h"

struct dirent64 {
    u64 ino;
    i64 off;
    unsigned short reclen;
    unsigned char type;
    char name[];
};

static u64 files, bytes, sum;
static int part;
static u64 buf64[8192];   /* 64 KiB, aligned for the word checksum */

/* Each level lists into its own buffer: a subfolder must not overwrite its parent's listing. */
static void walk(i64 dir, int depth) {
    if (depth > 60) return;
    char dents[8192];
    for (;;) {
        i64 n = xgetdents(dir, dents, sizeof dents);
        if (n <= 0) break;
        for (i64 at = 0; at < n;) {
            struct dirent64 *d = (struct dirent64 *)(dents + at);
            at += d->reclen;
            const char *name = d->name;
            if (name[0] == '.' && (name[1] == 0 || (name[1] == '.' && name[2] == 0))) continue;
            if (d->type != 4 && part == 3) continue;
            i64 fd = xopen(dir, name, O_RDONLY);
            if (fd < 0) continue;
            if (d->type == 4) {
                walk(fd, depth + 1);
            } else if (part == 2) {
                files++;
            } else {
                char *buf = (char *)buf64;
                for (;;) {
                    i64 got = xread(fd, buf, sizeof buf64);
                    if (got <= 0) break;
                    bytes += (u64)got;
                    if (part == 1) break;
                    /* Every word of what was read, so the read's bytes are all touched. */
                    for (i64 i = 0; i + 8 <= got; i += 8) sum = sum * 1000003ul + buf64[i / 8];
                }
                files++;
            }
            xclose(fd);
        }
    }
}

static inline u64 ticks(void) {
    u64 v;
    __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v));
    return v;
}

/* Walks the tree `passes` times (argv[1], default 1). Each pass's ticks are printed, so a first pass
 * that faults the image's pages in can be told from a later one. With `w` as argv[3], it first
 * creates one file, so a world with a layer reads through a layer that holds a change (ADR 0023). */
void c_main(i64 argc, char **argv) {
    i64 passes = 1;
    if (argc > 1) {
        passes = 0;
        for (char *p = argv[1]; *p >= '0' && *p <= '9'; p++) passes = passes * 10 + (*p - '0');
    }
    if (passes < 1) passes = 1;
    if (argc > 2 && argv[2][0] >= '0' && argv[2][0] <= '3') part = argv[2][0] - '0';
    if (argc > 3 && argv[3][0] == 'w') {
        i64 fd = sc(SYS_openat, AT_FDCWD, (i64)"written.txt", 0101, 0644, 0, 0);
        if (fd < 0) xexit(4);
        xclose(fd);
    }
    for (i64 pass = 0; pass < passes; pass++) {
        files = bytes = sum = 0;
        i64 root = xopen(AT_FDCWD, ".", O_DIRECTORY);
        if (root < 0) xexit(3);
        u64 t0 = ticks();
        walk(root, 0);
        u64 t1 = ticks();
        xclose(root);
        put("pass="); put_u64((u64)pass);
        put(" ticks="); put_u64(t1 - t0);
        put(" files="); put_u64(files);
        put(" bytes="); put_u64(bytes);
        put(" sum="); put_u64(sum);
        put("\n");
    }
}
