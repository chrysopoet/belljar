/* `exec PATH ARG0 ARG...`: replaces itself with PATH, given ARG0 ARG... and the environment
   FROM=exec (ADR 0032). `exec chain N`: replaces itself with itself, by its argv[0], N times, then
   prints "chain done". A refused execve prints its errno and exits 4. */
#include "sys.h"

#define SYS_execve 221

static int same(const char *a, const char *b) {
    while (*a && *a == *b) { a++; b++; }
    return *a == *b;
}

static void refused(i64 r) {
    put("execve refused: ");
    put_u64((u64)-r);
    put("\n");
    xexit(4);
}

void c_main(i64 argc, char **argv) {
    char *env[] = {"FROM=exec", 0};
    if (argc >= 3 && same(argv[1], "chain")) {
        u64 n = 0;
        for (const char *p = argv[2]; *p; p++) n = n * 10 + (u64)(*p - '0');
        if (n == 0) {
            put("chain done\n");
            xexit(0);
        }
        char num[24];
        int i = 23;
        num[i] = 0;
        n -= 1;
        do { num[--i] = (char)('0' + n % 10); n /= 10; } while (n && i > 0);
        char *args[] = {argv[0], "chain", num + i, 0};
        refused(sc(SYS_execve, (i64)argv[0], (i64)args, (i64)env, 0, 0, 0));
    }
    if (argc < 3) xexit(2);
    refused(sc(SYS_execve, (i64)argv[1], (i64)(argv + 2), (i64)env, 0, 0, 0));
}
