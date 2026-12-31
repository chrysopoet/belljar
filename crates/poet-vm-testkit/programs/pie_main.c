/* A position-independent program that names an interpreter: the interpreter runs first
   and jumps here. Prints one line and ends with status 0. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    (void)argc; (void)argv;
    put("main: ok\n");
    xexit(0);
}
