/* Writes "ABCDEFGH" to standard output `n` times (argv[1]), with `gap` counter ticks of spinning
 * between writes (argv[2]). Records the ticks of the first 4096 writes, and ends with a line that
 * gives their median in ticks, so a test can check the bytes and a measurement the time. The
 * writes go through the ring when the host has it on; the program does not know. */
#include "sys.h"

#define SAMPLES 4096

static u64 delta[SAMPLES];

#define ticks guest_ticks

static u64 number(const char *s) {
    u64 v = 0;
    for (; *s >= '0' && *s <= '9'; s++) v = v * 10 + (u64)(*s - '0');
    return v;
}

static int put_num(char *out, u64 v) {
    char tmp[24];
    int d = 0;
    do { tmp[d++] = (char)('0' + v % 10); v /= 10; } while (v);
    int k = 0;
    while (d) out[k++] = tmp[--d];
    return k;
}

void c_main(i64 argc, char **argv) {
    u64 n = argc > 1 ? number(argv[1]) : 0;
    u64 gap = argc > 2 ? number(argv[2]) : 0;
    static const char beat[8] = "ABCDEFGH";
    u64 kept = n < SAMPLES ? n : SAMPLES;
    for (u64 i = 0; i < n; i++) {
        if (gap) {
            u64 until = ticks() + gap;
            while (ticks() < until) {}
        }
        u64 t0 = ticks();
        xwrite(1, beat, 8);
        u64 d = ticks() - t0;
        if (i < kept) delta[i] = d;
    }
    /* Insertion sort of the samples: small, and no library. */
    for (u64 i = 1; i < kept; i++) {
        u64 v = delta[i];
        u64 j = i;
        while (j > 0 && delta[j - 1] > v) { delta[j] = delta[j - 1]; j--; }
        delta[j] = v;
    }
    char out[80];
    int k = 0;
    const char *head = "\nmedian_ticks=";
    for (int i = 0; head[i]; i++) out[k++] = head[i];
    k += put_num(out + k, kept ? delta[kept / 2] : 0);
    const char *mid = " n=";
    for (int i = 0; mid[i]; i++) out[k++] = mid[i];
    k += put_num(out + k, n);
    out[k++] = '\n';
    xwrite(1, out, (u64)k);
    xexit(0);
}
