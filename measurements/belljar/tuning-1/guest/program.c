// The guest of belljar tuning 1: a static aarch64 Linux program with no libc. The host writes a mode and its
// arguments into the control block at CTRL before the first instruction; the program writes its results
// there, calls the checkpoint (1003) between phases so the host can act, and exits.

#define NR_EXIT_GROUP 94
#define NR_GETPID 172
#define NR_GETPPID 173
#define NR_MAILBOX 1000
#define NR_NULL 1001
#define NR_RING 1002
#define NR_CHECKPOINT 1003
#define NR_FLOOR 999

typedef unsigned long u64;

struct ctrl {
    u64 mode;
    u64 a[7];
    u64 r[48];
};

#define CTRL ((volatile struct ctrl *)0x403C0000UL)

static inline long sys1(long nr, long a) {
    register long x8 __asm__("x8") = nr;
    register long x0 __asm__("x0") = a;
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8) : "memory");
    return x0;
}

static inline u64 ticks(void) {
    u64 v;
    __asm__ volatile("isb; mrs %0, cntvct_el0" : "=r"(v) : : "memory");
    return v;
}

static inline u64 frequency(void) {
    u64 v;
    __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(v));
    return v;
}

static inline u64 dczid(void) {
    u64 v;
    __asm__ volatile("mrs %0, dczid_el0" : "=r"(v));
    return v;
}

static u64 loop(long nr, u64 n, long arg) {
    long sum = 0;
    u64 t = ticks();
    for (u64 i = 0; i < n; i++) sum += sys1(nr, arg);
    u64 d = ticks() - t;
    CTRL->r[47] += (u64)sum;
    return d;
}

static void calls(void) {
    u64 n = CTRL->a[0];
    CTRL->r[0] = frequency();
    CTRL->r[1] = loop(NR_GETPID, n * 10, 0);
    CTRL->r[2] = loop(NR_GETPPID, n, 0);
    CTRL->r[3] = loop(NR_MAILBOX, n, 0);
    CTRL->r[4] = loop(NR_NULL, n, 0);
    // The ring: the host answers arg + 1; r6 counts wrong answers.
    long wrong = 0;
    u64 t = ticks();
    for (u64 i = 0; i < n; i++) wrong += sys1(NR_RING, (long)i) != (long)i + 1;
    CTRL->r[5] = ticks() - t;
    CTRL->r[6] = (u64)wrong;
    // A system call whose first argument looks like an SMCCC function ID. The host answers 0 when it sees it.
    CTRL->r[7] = (u64)sys1(NR_GETPPID, 0x84000000L);   // PSCI_VERSION, through the hv_vcpu_get_reg path
    CTRL->r[8] = (u64)sys1(NR_NULL, 0x84000000L);      // the same, through the null hvc
    CTRL->r[9] = (u64)sys1(NR_GETPPID, 0x80000000L);   // SMCCC_VERSION
}

static void touch(void) {
    volatile unsigned char *base = (volatile unsigned char *)CTRL->a[0];
    u64 n = CTRL->a[1] / CTRL->a[2], stride = CTRL->a[2];
    CTRL->r[0] = frequency();
    sys1(NR_CHECKPOINT, 1);
    u64 t = ticks();
    for (u64 i = 0; i < n; i++) base[i * stride] = 1;
    CTRL->r[1] = ticks() - t;
    sys1(NR_CHECKPOINT, 2);
    t = ticks();
    for (u64 i = 0; i < n; i++) base[i * stride] = 2;
    CTRL->r[2] = ticks() - t;
    sys1(NR_CHECKPOINT, 3);
    // The pass after the free: 0 reads a byte of each page, 1 zeroes each page with `dc zva`, 2 writes a byte.
    u64 nonzero = 0, after = CTRL->a[3];
    t = ticks();
    if (after == 1) {
        u64 block = 4UL << (dczid() & 0xf);
        for (u64 i = 0; i < n; i++)
            for (u64 o = 0; o < stride; o += block)
                __asm__ volatile("dc zva, %0" : : "r"(base + i * stride + o) : "memory");
    } else if (after == 2) {
        for (u64 i = 0; i < n; i++) base[i * stride] = 0;
    } else {
        for (u64 i = 0; i < n; i++) nonzero += base[i * stride] != 0;
    }
    CTRL->r[4] = ticks() - t;
    if (after != 0)
        for (u64 i = 0; i < n; i++) nonzero += base[i * stride] != 0;
    CTRL->r[3] = nonzero;
    t = ticks();
    for (u64 i = 0; i < n; i++) base[i * stride] = 3;
    CTRL->r[5] = ticks() - t;
    sys1(NR_CHECKPOINT, 4);
    CTRL->r[6] = n;
}

static void readall(void) {
    volatile unsigned char *base = (volatile unsigned char *)CTRL->a[0];
    u64 n = CTRL->a[1] / CTRL->a[2], stride = CTRL->a[2];
    CTRL->r[0] = frequency();
    sys1(NR_CHECKPOINT, 1);
    u64 sum = 0, t = ticks();
    for (u64 i = 0; i < n; i++) sum += base[i * stride];
    CTRL->r[1] = ticks() - t;
    CTRL->r[2] = sum;
    t = ticks();
    for (u64 i = 0; i < n; i++) sum += base[i * stride];
    CTRL->r[3] = ticks() - t;
    sys1(NR_CHECKPOINT, 2);
    CTRL->r[6] = n;
}

// The floor of a system call: an `svc` that the sentry answers with `eret` at its vector, against the same
// loop with no call, and getpid in the same run.
static void floor_calls(void) {
    u64 n = CTRL->a[0];
    CTRL->r[0] = frequency();
    long sum = 0;
    u64 t = ticks();
    for (u64 i = 0; i < n; i++) {
        long v = (long)i;
        __asm__ volatile("" : "+r"(v));
        sum += v;
    }
    CTRL->r[1] = ticks() - t;
    CTRL->r[47] += (u64)sum;
    CTRL->r[2] = loop(NR_FLOOR, n, 0);
    CTRL->r[3] = loop(NR_GETPID, n, 0);
}

static void spin_ticks(u64 d) {
    u64 t = ticks();
    while (ticks() - t < d) {}
}

// The ring when the guest works between calls: n calls, `gap` ticks of work before each. Only the calls are
// timed. r2 counts wrong answers, r3 the calls slower than `slow` ticks.
static void ring_gap(void) {
    u64 n = CTRL->a[0], gap = CTRL->a[1], slow = CTRL->a[2];
    CTRL->r[0] = frequency();
    u64 total = 0, wrong = 0, slower = 0;
    for (u64 i = 0; i < n; i++) {
        spin_ticks(gap);
        u64 t = ticks();
        long v = sys1(NR_RING, (long)i);
        u64 d = ticks() - t;
        total += d;
        slower += d > slow;
        wrong += v != (long)i + 1;
    }
    CTRL->r[1] = total;
    CTRL->r[2] = wrong;
    CTRL->r[3] = slower;
}

// Files of an image read whole: n files of `size` bytes at `base`. a[3] = 0 copies each into the buffer at
// a[4] and sums the buffer, as `read` would; 1 sums the file where it is mapped. Twice: the first pass maps the
// pages, the second is warm.
static u64 sum_words(const volatile u64 *p, u64 words) {
    u64 s = 0;
    for (u64 i = 0; i < words; i += 4) s += p[i] + p[i + 1] + p[i + 2] + p[i + 3];
    return s;
}

static void copy_words(u64 *d, const u64 *s, u64 words) {
    for (u64 i = 0; i < words; i += 8) {
        u64 a = s[i], b = s[i + 1], c = s[i + 2], e = s[i + 3];
        u64 f = s[i + 4], g = s[i + 5], h = s[i + 6], k = s[i + 7];
        d[i] = a; d[i + 1] = b; d[i + 2] = c; d[i + 3] = e;
        d[i + 4] = f; d[i + 5] = g; d[i + 6] = h; d[i + 7] = k;
    }
}

// a[5], when not 0, is the part of each file read, in bytes, from its start (ADR 0004: a guest that maps part of
// a file).
static void files(void) {
    const u64 *base = (const u64 *)CTRL->a[0];
    u64 n = CTRL->a[1], size = CTRL->a[2], mapped = CTRL->a[3];
    u64 *buf = (u64 *)CTRL->a[4];
    u64 part = CTRL->a[5] ? CTRL->a[5] : size;
    u64 stride = size / 8, words = part / 8;
    CTRL->r[0] = frequency();
    sys1(NR_CHECKPOINT, 1);
    for (int pass = 0; pass < 2; pass++) {
        u64 sum = 0, t = ticks();
        for (u64 f = 0; f < n; f++) {
            const u64 *file = base + f * stride;
            if (mapped) {
                sum += sum_words(file, words);
            } else {
                copy_words(buf, file, words);
                sum += sum_words(buf, words);
            }
        }
        CTRL->r[1 + pass * 2] = ticks() - t;
        CTRL->r[2 + pass * 2] = sum;
    }
    sys1(NR_CHECKPOINT, 2);
}

// A program that frees and allocates in a loop (ADR 0004, decision 5's warm reserve): `size` bytes at `base`,
// one byte per `stride` page, `loops` times. Each loop takes the memory back (every page zeroed with dc zva, as
// the sentry must: a page given back may keep its old bytes until the system takes it), uses it (a byte of each
// page), and frees it (checkpoint 3: the host gives back what is above `reserve`, so those pages fault in again
// next loop; the reserve stays mapped and warm). r1 is the ticks of all loops, checkpoints included; r2 counts
// nonzero bytes seen after the zeroing.
static void reserve_loop(void) {
    volatile unsigned char *base = (volatile unsigned char *)CTRL->a[0];
    u64 size = CTRL->a[1], stride = CTRL->a[2], loops = CTRL->a[3];
    u64 n = size / stride;
    u64 block = 4UL << (dczid() & 0xf);
    CTRL->r[0] = frequency();
    for (u64 i = 0; i < n; i++) base[i * stride] = 1;
    sys1(NR_CHECKPOINT, 3);
    u64 nonzero = 0, t = ticks();
    for (u64 l = 0; l < loops; l++) {
        for (u64 i = 0; i < n; i++)
            for (u64 o = 0; o < stride; o += block)
                __asm__ volatile("dc zva, %0" : : "r"(base + i * stride + o) : "memory");
        for (u64 i = 0; i < n; i++) nonzero += base[i * stride] != 0;
        for (u64 i = 0; i < n; i++) base[i * stride] = 1;
        sys1(NR_CHECKPOINT, 3);
    }
    CTRL->r[1] = ticks() - t;
    CTRL->r[2] = nonzero;
}

void _start(void) {
    switch (CTRL->mode) {
    case 8: reserve_loop(); break;
    case 2: calls(); break;
    case 3: touch(); break;
    case 4: readall(); break;
    case 5: floor_calls(); break;
    case 6: ring_gap(); break;
    case 7: files(); break;
    default: break;
    }
    sys1(NR_EXIT_GROUP, 0);
    for (;;) {}
}
