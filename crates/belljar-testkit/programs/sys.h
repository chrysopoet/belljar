/* Raw Linux system calls for aarch64, and the entry point. The test programs need no C library. */
typedef unsigned long u64;
typedef long i64;

static inline i64 sc(i64 n, i64 a, i64 b, i64 c, i64 d, i64 e, i64 f) {
    register i64 x8 __asm__("x8") = n;
    register i64 x0 __asm__("x0") = a;
    register i64 x1 __asm__("x1") = b;
    register i64 x2 __asm__("x2") = c;
    register i64 x3 __asm__("x3") = d;
    register i64 x4 __asm__("x4") = e;
    register i64 x5 __asm__("x5") = f;
    __asm__ volatile("svc #0" : "+r"(x0) : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5) : "memory");
    return x0;
}

#define SYS_getdents64 61
#define SYS_close 57
#define SYS_read 63
#define SYS_write 64
#define SYS_openat 56
#define SYS_exit_group 94
#define AT_FDCWD (-100)
#define O_RDONLY 0
#define O_DIRECTORY 0200000

static inline i64 xwrite(int fd, const void *buf, u64 n) { return sc(SYS_write, fd, (i64)buf, (i64)n, 0, 0, 0); }
static inline i64 xopen(i64 dirfd, const char *path, i64 flags) { return sc(SYS_openat, dirfd, (i64)path, flags, 0, 0, 0); }
static inline i64 xread(i64 fd, void *buf, u64 n) { return sc(SYS_read, fd, (i64)buf, (i64)n, 0, 0, 0); }
static inline i64 xclose(i64 fd) { return sc(SYS_close, fd, 0, 0, 0, 0, 0); }
static inline i64 xgetdents(i64 fd, void *buf, u64 n) { return sc(SYS_getdents64, fd, (i64)buf, (i64)n, 0, 0, 0); }
static inline void xexit(int status) { sc(SYS_exit_group, status, 0, 0, 0, 0, 0); for (;;) {} }

static u64 slen(const char *s) { u64 n = 0; while (s[n]) n++; return n; }
static void put(const char *s) { xwrite(1, s, slen(s)); }
static __attribute__((unused)) void put_u64(u64 v) {
    char buf[24];
    int i = 23;
    buf[i] = 0;
    do { buf[--i] = (char)('0' + v % 10); v /= 10; } while (v && i > 0);
    put(buf + i);
}

/* The entry: the stack pointer holds argc, argv, NULL, envp, NULL, auxv. */
void c_main(i64 argc, char **argv);
void c_start(i64 *sp) {
    c_main(sp[0], (char **)(sp + 1));
    xexit(0);
}
__asm__(".global _start\n_start:\n  mov x0, sp\n  bl c_start\n  brk #0\n");
