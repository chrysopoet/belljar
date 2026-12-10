/* Writes to the sentry's own memory, which a program may not touch. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    *(volatile unsigned long *)0x40001000ul = 1;
    xexit(0);
}
