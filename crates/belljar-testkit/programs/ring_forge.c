/* Writes to the ring's address, in the sentry's block, which the program has no access to. The
 * run must end in a fault: a program cannot forge a request (ADR 0017, the ring is in the sentry's block). */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    volatile u64 *ring = (volatile u64 *)0x40100400UL;
    ring[0] = 1; /* the sequence number: a forged request, if the block were the program's */
    xexit(0);
}
