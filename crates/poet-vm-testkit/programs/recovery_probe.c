/* Measures post-trap cache and DTLB recovery inside a poet-vm guest using serialized cntvct_el0
 * timing and deterministic Sattolo pointer-chase cycles across three working sets matching
 * materith/cpu/syscall-ipc-recovery:
 *   - L1D:  16 KiB  (128 nodes, 128 B stride, 1024 rounds)
 *   - L2:   2 MiB   (16384 nodes, 128 B stride, 64 rounds)
 *   - DTLB: 16 MiB  (1024 pages, 16 KiB stride, 128 rounds)
 *
 * argv[1] selects the mode:
 *   - "pure":   no traps inside rounds (isolates Stage-2 nested translation cost)
 *   - "sentry": EL0 -> EL1 getpid() answered inside sentry (0 extra host VM exits)
 *   - "vmexit": getrandom() forwarded via hvc #0 to the host (genuine host VM exits)
 *
 * Emits one JSON line with serialized tick totals and a deterministic checksum identical across
 * host and guest modes. */
#include "sys.h"

#define SYS_getrandom 278

#define L1_NODES 128UL
#define L1_STRIDE_U64 16UL /* 128 B */
#define L1_BYTES (L1_NODES * L1_STRIDE_U64 * 8UL)
#define L1_ROUNDS 1024UL

#define L2_NODES 16384UL
#define L2_STRIDE_U64 16UL /* 128 B */
#define L2_BYTES (L2_NODES * L2_STRIDE_U64 * 8UL)
#define L2_ROUNDS 64UL

#define DTLB_NODES 1024UL
#define DTLB_STRIDE_U64 2048UL /* 16 KiB Apple Silicon page */
#define DTLB_BYTES (DTLB_NODES * DTLB_STRIDE_U64 * 8UL)
#define DTLB_ROUNDS 128UL

#define TRAP_BURST 2000UL

static inline u64 serialized_ticks(void) {
    u64 v;
    __asm__ volatile("isb\n\tmrs %0, cntvct_el0\n\tisb" : "=r"(v) : : "memory");
    return v;
}

static u64 splitmix64(u64 *state) {
    u64 z = (*state += 0x9E3779B97F4A7C15UL);
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
    return z ^ (z >> 31);
}

/* Builds a single-cycle Sattolo permutation over `nodes` elements and writes the byte-aligned
 * u64-index pointer-chase links into `buf` (spaced by `stride_u64`). */
static void init_cycle(u64 *buf, u64 *perm, u64 nodes, u64 stride_u64, u64 seed) {
    for (u64 i = 0; i < nodes; i++) {
        perm[i] = i;
    }
    u64 st = seed;
    for (u64 i = nodes - 1; i > 0; i--) {
        u64 j = splitmix64(&st) % i;
        u64 tmp = perm[i];
        perm[i] = perm[j];
        perm[j] = tmp;
    }
    for (u64 i = 0; i < nodes; i++) {
        u64 cur = perm[i];
        u64 nxt = perm[(i + 1 == nodes) ? 0 : (i + 1)];
        buf[cur * stride_u64] = nxt * stride_u64;
    }
}

static u64 chase(const u64 *buf, u64 steps, u64 *checksum) {
    u64 cur = 0;
    u64 acc = *checksum;
    for (u64 i = 0; i < steps; i++) {
        cur = buf[cur];
        acc = (acc ^ cur) + 0x9E3779B97F4A7C15UL;
    }
    __asm__ volatile("" : "+r"(cur), "+r"(acc) : : "memory");
    *checksum = acc;
    return cur;
}

static int streq(const char *a, const char *b) {
    while (*a && *b) {
        if (*a != *b) return 0;
        a++;
        b++;
    }
    return *a == *b;
}

static inline void do_trap(int mode) {
    if (mode == 1) {
        (void)sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
    } else if (mode == 2) {
        u64 rnd = 0;
        (void)sc(SYS_getrandom, (i64)&rnd, 8, 0, 0, 0, 0);
    }
}

static u64 *alloc_zeroed(u64 bytes) {
    i64 addr = xmmap(bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (addr <= 0) xexit(2);
    unsigned char *p = (unsigned char *)addr;
    /* Pre-fault every 4 KiB page before any timed window. */
    for (u64 off = 0; off < bytes; off += 4096UL) {
        p[off] = 0;
    }
    return (u64 *)addr;
}

void c_main(i64 argc, char **argv) {
    const char *mode_name = argc > 1 ? argv[1] : "pure";
    int mode = 0;
    if (streq(mode_name, "pure")) {
        mode = 0;
    } else if (streq(mode_name, "sentry")) {
        mode = 1;
    } else if (streq(mode_name, "vmexit")) {
        mode = 2;
    } else {
        xexit(1);
    }

    u64 *perm = alloc_zeroed(L2_NODES * 8UL);
    u64 *l1 = alloc_zeroed(L1_BYTES);
    u64 *l2 = alloc_zeroed(L2_BYTES);
    u64 *dtlb = alloc_zeroed(DTLB_BYTES);

    init_cycle(l1, perm, L1_NODES, L1_STRIDE_U64, 0x5EEDC0DE12345678UL);
    init_cycle(l2, perm, L2_NODES, L2_STRIDE_U64, 0x5EEDC0DE12345679UL);
    init_cycle(dtlb, perm, DTLB_NODES, DTLB_STRIDE_U64, 0x5EEDC0DE1234567AUL);

    /* Warm trap path once outside timed windows. */
    do_trap(mode);

    u64 trap_ticks = 0;
    if (mode != 0) {
        u64 t0 = serialized_ticks();
        for (u64 i = 0; i < TRAP_BURST; i++) {
            do_trap(mode);
        }
        trap_ticks = serialized_ticks() - t0;
    }

    u64 checksum = 0x123456789ABCDEF0UL;
    u64 warm_dummy = 0;

    /* L1D recovery: warm 16 KiB -> trap -> timed 16 KiB chase. */
    u64 l1_ticks = 0;
    for (u64 r = 0; r < L1_ROUNDS; r++) {
        (void)chase(l1, L1_NODES, &warm_dummy);
        do_trap(mode);
        u64 t0 = serialized_ticks();
        (void)chase(l1, L1_NODES, &checksum);
        l1_ticks += serialized_ticks() - t0;
    }

    /* L2 recovery: warm 2 MiB -> trap -> timed 2 MiB chase. */
    u64 l2_ticks = 0;
    for (u64 r = 0; r < L2_ROUNDS; r++) {
        (void)chase(l2, L2_NODES, &warm_dummy);
        do_trap(mode);
        u64 t0 = serialized_ticks();
        (void)chase(l2, L2_NODES, &checksum);
        l2_ticks += serialized_ticks() - t0;
    }

    /* DTLB recovery: warm 1024x16 KiB pages -> trap -> timed 1024-page chase. */
    u64 dtlb_ticks = 0;
    for (u64 r = 0; r < DTLB_ROUNDS; r++) {
        (void)chase(dtlb, DTLB_NODES, &warm_dummy);
        do_trap(mode);
        u64 t0 = serialized_ticks();
        (void)chase(dtlb, DTLB_NODES, &checksum);
        dtlb_ticks += serialized_ticks() - t0;
    }

    __asm__ volatile("" : : "r"(warm_dummy) : "memory");

    put("{\"mode\":\"");
    put(mode_name);
    put("\",\"frequency_hz\":");
    put_u64(guest_ticks_per_second());
    put(",\"trap_calls\":");
    put_u64(mode == 0 ? 0UL : TRAP_BURST);
    put(",\"trap_ticks\":");
    put_u64(trap_ticks);
    put(",\"l1_rounds\":");
    put_u64(L1_ROUNDS);
    put(",\"l1_ticks\":");
    put_u64(l1_ticks);
    put(",\"l2_rounds\":");
    put_u64(L2_ROUNDS);
    put(",\"l2_ticks\":");
    put_u64(l2_ticks);
    put(",\"dtlb_rounds\":");
    put_u64(DTLB_ROUNDS);
    put(",\"dtlb_ticks\":");
    put_u64(dtlb_ticks);
    put(",\"checksum\":");
    put_u64(checksum);
    put("}\n");

    xexit(0);
}
