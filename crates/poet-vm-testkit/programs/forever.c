/* Never ends on its own, for the cancel of a run. `spin` loops in the program with
   no call, so only a stop of its vCPU ends it; `sleep` sleeps in nanosleep, a wait on the host;
   `threads` starts two threads that spin while the first sleeps. `work N` is the exception: it
   does N million rounds of arithmetic with no call and ends, a fixed load to time. */
#include "clone.h"

struct timespec { i64 sec; i64 nsec; };

static void spin(struct thread *t) {
    (void)t;
    for (;;) { __asm__ volatile("" ::: "memory"); }
}

static void sleep_forever(void) {
    struct timespec ts = { 1, 0 };
    for (;;) sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
}

static void work(const char *s) {
    u64 rounds = 0;
    while (*s >= '0' && *s <= '9') rounds = rounds * 10 + (u64)(*s++ - '0');
    u64 x = 1;
    for (u64 i = 0; i < rounds * 1000000; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        __asm__ volatile("" : "+r"(x));
    }
    put_u64(x >> 56);
    put("\n");
}

void c_main(i64 argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "spin";
    put("started\n");
    if (mode[0] == 'w') {
        work(argc > 2 ? argv[2] : "0");
        return;
    }
    if (mode[0] == 's' && mode[1] == 'l') sleep_forever();
    if (mode[0] == 't') {
        spawn(0, spin);
        spawn(1, spin);
        sleep_forever();
    }
    spin(0);
}
