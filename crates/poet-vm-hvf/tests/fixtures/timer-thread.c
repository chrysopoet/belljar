/* Build on aarch64 Linux with glibc, using cc -static -pthread -lrt. */
#define _GNU_SOURCE
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <time.h>
#include <unistd.h>

static atomic_int result;

static void tick(union sigval arg) {
    atomic_store(&result, arg.sival_int);
}

int main(void) {
    timer_t timer;
    struct sigevent event = {
        .sigev_notify = SIGEV_THREAD,
        .sigev_notify_function = tick,
        .sigev_value.sival_int = 42
    };
    struct itimerspec once = {.it_value.tv_nsec = 10000000};
    if (timer_create(CLOCK_MONOTONIC, &event, &timer)) return 1;
    if (timer_settime(timer, 0, &once, NULL)) return 2;
    for (int i = 0; i < 200 && !atomic_load(&result); ++i) usleep(10000);
    if (atomic_load(&result) != 42) return 3;
    if (timer_delete(timer)) return 4;
    puts("callback 42");
    return 0;
}
