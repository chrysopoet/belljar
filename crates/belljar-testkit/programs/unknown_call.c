/* Makes a system call number that belljar does not answer. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    sc(1000, 0, 0, 0, 0, 0, 0);
    xexit(0);
}
