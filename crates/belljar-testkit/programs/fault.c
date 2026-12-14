/* Writes to the sentry's own memory, which a program may not touch; or, given a decimal address,
   reads that address. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    if (argc > 1) {
        unsigned long at = 0;
        for (const char *c = argv[1]; *c; c++) at = at * 10 + (unsigned long)(*c - '0');
        xexit((int)*(volatile unsigned char *)at);
    }
    *(volatile unsigned long *)0x40001000ul = 1;
    xexit(0);
}
