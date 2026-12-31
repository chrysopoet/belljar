/* Prints AT_HWCAP and AT_HWCAP2 from its auxiliary vector, a line each, in decimal. */
#include "sys.h"

void c_main(i64 argc, char **argv) {
    char **e = argv + argc + 1;
    while (*e) e++;
    u64 hwcap = 0, hwcap2 = 0;
    for (u64 *aux = (u64 *)(e + 1); aux[0] != 0; aux += 2) {
        if (aux[0] == 16) hwcap = aux[1];
        if (aux[0] == 26) hwcap2 = aux[1];
    }
    put("hwcap: ");
    put_u64(hwcap);
    put("\nhwcap2: ");
    put_u64(hwcap2);
    put("\n");
}
