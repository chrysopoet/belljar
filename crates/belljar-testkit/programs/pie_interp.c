/* A stand-in for a dynamic loader (ADR 0027): a position-independent program with no interpreter
   of its own. It checks the auxiliary vector a program with an interpreter is given, prints each
   check, and jumps to the program's entry with the stack as it found it, as a loader does. */
#include "sys.h"

#define AT_PHDR 3
#define AT_PHENT 4
#define AT_PHNUM 5
#define AT_PAGESZ 6
#define AT_BASE 7
#define AT_ENTRY 9
#define AT_RANDOM 25
#define AT_EXECFN 31

static int failed;
static void check(const char *name, int held) {
    put(name);
    put(held ? ": ok\n" : ": FAILED\n");
    if (!held) failed++;
}

static u64 aux(u64 *v, u64 type) {
    for (; v[0]; v += 2) if (v[0] == type) return v[1];
    return 0;
}

void c_main(i64 argc, char **argv) { (void)argc; (void)argv; }

void interp_start(i64 *sp) {
    u64 *p = (u64 *)sp + 1 + sp[0] + 1;   /* past argc, argv and its NULL */
    while (*p) p++;                         /* past envp */
    u64 *v = p + 1;
    u64 base = aux(v, AT_BASE), entry = aux(v, AT_ENTRY), phdr = aux(v, AT_PHDR);
    check("the interpreter is told where it is", base != 0 && (u64)&interp_start > base);
    check("the program's entry is given", entry != 0 && entry != (u64)&interp_start);
    check("the page is 4 KiB", aux(v, AT_PAGESZ) == 4096);
    check("the program's headers are given", phdr != 0 && aux(v, AT_PHENT) == 56 && aux(v, AT_PHNUM) >= 2);
    /* The first program header of a position-independent program is PT_PHDR (6) or PT_LOAD (1). */
    unsigned int first = phdr ? *(unsigned int *)phdr : 0;
    check("the headers are in memory", first == 6 || first == 1);
    check("16 random bytes are given", aux(v, AT_RANDOM) != 0);
    /* AT_EXECFN is the file's name, a string of its own as on Linux: here the same as argv[0]. */
    const char *execfn = (const char *)aux(v, AT_EXECFN), *arg0 = ((char **)(sp + 1))[0];
    int same = execfn != 0;
    for (int i = 0; same && (execfn[i] || arg0[i]); i++) same = execfn[i] == arg0[i];
    check("the program's name is given", same);
    if (failed) xexit(10 + failed);
    /* Jump to the program with the stack it was given. */
    __asm__ volatile("mov sp, %0\n br %1" : : "r"(sp), "r"(entry) : "memory");
    for (;;) {}
}
__asm__(".global _start_interp\n_start_interp:\n  mov x0, sp\n  bl interp_start\n  brk #0\n");
