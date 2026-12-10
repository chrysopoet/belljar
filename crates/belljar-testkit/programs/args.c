/* Prints whether it started with every register clear (as a program `execve` starts, ADR 0032),
   then each argument and each environment string on a line of its own. */
#define OWN_START
#include "sys.h"

/* x9 gathers every general register, d0 and d31, TPIDR_EL0 and FPCR by OR before any is used.
   The SIMD reads are encoded, as the program is built without SIMD: fmov x10, d0 and d31. */
__asm__(".global _start\n_start:\n"
        "  orr x9, x9, x0\n  orr x9, x9, x1\n  orr x9, x9, x2\n  orr x9, x9, x3\n"
        "  orr x9, x9, x4\n  orr x9, x9, x5\n  orr x9, x9, x6\n  orr x9, x9, x7\n"
        "  orr x9, x9, x8\n  orr x9, x9, x10\n  orr x9, x9, x11\n  orr x9, x9, x12\n"
        "  orr x9, x9, x13\n  orr x9, x9, x14\n  orr x9, x9, x15\n  orr x9, x9, x16\n"
        "  orr x9, x9, x17\n  orr x9, x9, x18\n  orr x9, x9, x19\n  orr x9, x9, x20\n"
        "  orr x9, x9, x21\n  orr x9, x9, x22\n  orr x9, x9, x23\n  orr x9, x9, x24\n"
        "  orr x9, x9, x25\n  orr x9, x9, x26\n  orr x9, x9, x27\n  orr x9, x9, x28\n"
        "  orr x9, x9, x29\n  orr x9, x9, x30\n"
        "  .inst 0x9e66000a\n  orr x9, x9, x10\n"
        "  .inst 0x9e6603ea\n  orr x9, x9, x10\n"
        "  mrs x10, tpidr_el0\n  orr x9, x9, x10\n"
        "  mrs x10, s3_3_c4_c4_0\n  orr x9, x9, x10\n"
        "  mov x0, sp\n  mov x1, x9\n  bl c_start_regs\n  brk #0\n");

void c_start_regs(i64 *sp, u64 regs) {
    i64 argc = sp[0];
    char **argv = (char **)(sp + 1);
    put(regs == 0 ? "registers: clear\n" : "registers: not clear\n");
    for (i64 i = 0; i < argc; i++) {
        put("arg: ");
        put(argv[i]);
        put("\n");
    }
    for (char **e = argv + argc + 1; *e; e++) {
        put("env: ");
        put(*e);
        put("\n");
    }
    xexit(0);
}
