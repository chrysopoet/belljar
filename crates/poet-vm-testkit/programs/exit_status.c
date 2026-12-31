/* Writes one line, and ends with status 42. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    put("exiting\n");
    xexit(42);
}
