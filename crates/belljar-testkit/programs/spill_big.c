/* Writes MiB of a pattern to a file, one MiB a call, then reads it back and checks every byte
 * (ADR 0023): `spill_big MIB`. Past the layer's budget in memory, the writes spill. Prints
 * `wrote=N checked=N` and ends with 0, or 1 when a byte differs. */
#include "sys.h"

#define O_WRONLY 1
#define O_CREAT 0100
#define MIB (1u << 20)

static unsigned char chunk[MIB];

static u64 parse(const char *s) { u64 v = 0; while (*s >= '0' && *s <= '9') v = v * 10 + (u64)(*s++ - '0'); return v; }

static unsigned char at(u64 i) { return (unsigned char)((i * 2654435761u) >> 13); }

void c_main(i64 argc, char **argv) {
    u64 mib = argc > 1 ? parse(argv[1]) : 80;
    i64 fd = sc(SYS_openat, AT_FDCWD, (i64)"big.bin", O_CREAT | O_WRONLY, 0644, 0, 0);
    if (fd < 0) xexit(2);
    u64 wrote = 0;
    for (u64 m = 0; m < mib; m++) {
        for (u64 i = 0; i < MIB; i++) chunk[i] = at(m * MIB + i);
        u64 done = 0;
        while (done < MIB) {
            i64 n = xwrite((int)fd, chunk + done, MIB - done);
            if (n <= 0) xexit(3);
            done += (u64)n;
        }
        wrote += MIB;
    }
    xclose(fd);
    fd = xopen(AT_FDCWD, "big.bin", O_RDONLY);
    if (fd < 0) xexit(4);
    u64 checked = 0;
    int bad = 0;
    for (;;) {
        i64 n = xread(fd, chunk, MIB);
        if (n < 0) xexit(5);
        if (n == 0) break;
        for (i64 i = 0; i < n; i++) if (chunk[i] != at(checked + (u64)i)) bad = 1;
        checked += (u64)n;
    }
    put("wrote="); put_u64(wrote); put(" checked="); put_u64(checked); put("\n");
    xexit(bad || checked != wrote);
}
