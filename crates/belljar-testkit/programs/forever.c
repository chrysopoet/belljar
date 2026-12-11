/* Never ends on its own, for the cancel of a run (ADR 0056). `spin` loops in the program with
   no call, so only a stop of its vCPU ends it; `sleep` sleeps in nanosleep, a wait on the host;
   `threads` starts two threads that spin while the first sleeps. */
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

void c_main(i64 argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "spin";
    put("started\n");
    if (mode[0] == 's' && mode[1] == 'l') sleep_forever();
    if (mode[0] == 't') {
        spawn(0, spin);
        spawn(1, spin);
        sleep_forever();
    }
    spin(0);
}
