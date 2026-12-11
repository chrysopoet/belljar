/* Event counters, epoll sets and a JIT's cache instructions in a world (ADR 0061). The first
   argument is the case:

     wait         a thread adds to an event counter after 20 ms while the first waits for it in
                  `epoll_pwait` with no limit, edge-triggered; then a wait with a limit of 30 ms
                  and nothing to report answers 0; prints "wait ok"
     cache        reads CTR_EL0, writes an instruction into memory, cleans and invalidates it by
                  address (`dc cvau`, `ic ivau`) and runs it; prints "cache ok"
     bench M      M round trips between two threads, each adding to the other's counter and
                  waiting for its own in `epoll_pwait`; prints {"round_trip","rounds","frequency"}

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_eventfd2 19
#define SYS_epoll_create1 20
#define SYS_epoll_ctl 21
#define SYS_epoll_pwait 22
#define EFD_NONBLOCK 04000
#define EPOLL_CTL_ADD 1
#define EPOLLIN 1
#define EPOLLET (1u << 31)

struct epoll_event { unsigned events; unsigned pad; u64 data; };
struct timespec { i64 sec; i64 nsec; };

static void sleep_ns(u64 ns) {
    struct timespec ts = { (i64)(ns / 1000000000), (i64)(ns % 1000000000) };
    sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
}

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static i64 counter(void) { return sc(SYS_eventfd2, 0, EFD_NONBLOCK, 0, 0, 0, 0); }

static i64 watch(i64 ep, i64 fd, unsigned events, u64 data) {
    struct epoll_event e = { events, 0, data };
    return sc(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, fd, (i64)&e, 0, 0);
}

static i64 wait_for(i64 ep, struct epoll_event *out, i64 ms) {
    return sc(SYS_epoll_pwait, ep, (i64)out, 8, ms, 0, 8);
}

static void add(i64 fd, u64 v) {
    if (xwrite((int)fd, &v, 8) != 8) xexit(90);
}

static i64 late;

static void late_adder(struct thread *t) {
    (void)t;
    sleep_ns(20000000);
    add(late, 3);
}

static void wait_case(void) {
    struct epoll_event got[8];
    i64 ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
    late = counter();
    if (ep < 0 || late < 0) xexit(10);
    if (watch(ep, late, EPOLLIN | EPOLLET, 77) != 0) xexit(11);
    if (spawn(1, late_adder) <= 0) xexit(12);
    u64 freq = guest_ticks_per_second();
    u64 t0 = guest_ticks();
    /* Nothing is ready: the wait lasts until the other thread adds, about 20 ms. */
    if (wait_for(ep, got, -1) != 1 || got[0].events != EPOLLIN || got[0].data != 77) xexit(13);
    if ((guest_ticks() - t0) * 1000 < freq * 15) xexit(14);
    join(1);
    /* Edge-triggered: the counter is still readable, but nothing changed, so a wait with a limit
       answers 0 after about 30 ms. */
    t0 = guest_ticks();
    if (wait_for(ep, got, 30) != 0) xexit(15);
    u64 waited = guest_ticks() - t0;
    if (waited * 1000 < freq * 25 || waited * 1000 > freq * 2000) xexit(16);
    u64 v = 0;
    if (xread((int)late, &v, 8) != 8 || v != 3) xexit(17);
    put("wait ok\n");
}

/* The page a JIT writes code into: `mov w0, #42; ret`, written at run time. */
static unsigned code[1024] __attribute__((aligned(4096)));

static void cache_case(void) {
    u64 ctr;
    __asm__ volatile("mrs %0, ctr_el0" : "=r"(ctr));
    u64 dline = 4u << ((ctr >> 16) & 0xf);
    u64 iline = 4u << (ctr & 0xf);
    if (dline < 16 || iline < 16) xexit(20);
    code[0] = 0x52800540; /* mov w0, #42 */
    code[1] = 0xd65f03c0; /* ret */
    __asm__ volatile("dc cvau, %0" ::"r"(code) : "memory");
    __asm__ volatile("dsb ish" ::: "memory");
    __asm__ volatile("ic ivau, %0" ::"r"(code) : "memory");
    __asm__ volatile("dsb ish\nisb" ::: "memory");
    int (*fn)(void) = (int (*)(void))(void *)code;
    if (fn() != 42) xexit(21);
    put("cache ok\n");
}

static i64 ping, pong, ping_ep, pong_ep;
static u64 rounds;

static void echo(struct thread *t) {
    (void)t;
    struct epoll_event got[8];
    u64 v;
    for (u64 i = 0; i < rounds; i++) {
        if (wait_for(ping_ep, got, -1) != 1) xexit(30);
        if (xread((int)ping, &v, 8) != 8) xexit(31);
        add(pong, 1);
    }
}

static void bench_case(u64 m) {
    struct epoll_event got[8];
    rounds = m;
    ping = counter();
    pong = counter();
    ping_ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
    pong_ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
    if (ping < 0 || pong < 0 || ping_ep < 0 || pong_ep < 0) xexit(32);
    if (watch(ping_ep, ping, EPOLLIN, 1) != 0 || watch(pong_ep, pong, EPOLLIN, 2) != 0) xexit(33);
    if (spawn(1, echo) <= 0) xexit(34);
    u64 v;
    u64 t0 = guest_ticks();
    for (u64 i = 0; i < m; i++) {
        add(ping, 1);
        if (wait_for(pong_ep, got, -1) != 1) xexit(35);
        if (xread((int)pong, &v, 8) != 8) xexit(36);
    }
    u64 ticks = guest_ticks() - t0;
    join(1);
    put("{\"round_trip\":");
    put_u64(ticks);
    put(",\"rounds\":");
    put_u64(m);
    put(",\"frequency\":");
    put_u64(guest_ticks_per_second());
    put("}\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(2);
    if (same(argv[1], "wait")) wait_case();
    else if (same(argv[1], "cache")) cache_case();
    else if (same(argv[1], "bench") && argc > 2) bench_case(number(argv[2]));
    else xexit(3);
}
