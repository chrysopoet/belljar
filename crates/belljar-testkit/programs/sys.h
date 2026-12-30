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

/* The entry: the stack pointer holds argc, argv, NULL, envp, NULL, auxv. A program that defines
   OWN_START has its own. */
#ifndef OWN_START
void c_main(i64 argc, char **argv);
void c_start(i64 *sp) {
    c_main(sp[0], (char **)(sp + 1));
    xexit(0);
}
__asm__(".global _start\n_start:\n  mov x0, sp\n  bl c_start\n  brk #0\n");
#endif

/* Memory calls, and the guest counter, which EL0 may read. */
#define SYS_brk 214
#define SYS_munmap 215
#define SYS_mmap 222
#define SYS_mprotect 226
#define SYS_madvise 233
#define SYS_getpid 172
#define MADV_DONTNEED 4
#define MADV_FREE 8
#define PROT_NONE 0
#define PROT_READ 1
#define PROT_WRITE 2
#define PROT_EXEC 4
#define MAP_PRIVATE 0x02
#define MAP_ANONYMOUS 0x20
static inline i64 xmmap(u64 len, i64 prot, i64 flags, i64 fd) { return sc(SYS_mmap, 0, (i64)len, prot, flags, fd, 0); }
static inline i64 xmunmap(void *addr, u64 len) { return sc(SYS_munmap, (i64)addr, (i64)len, 0, 0, 0, 0); }
static inline i64 xbrk(u64 addr) { return sc(SYS_brk, (i64)addr, 0, 0, 0, 0, 0); }
static inline i64 xmadvise(void *addr, u64 len, i64 advice) { return sc(SYS_madvise, (i64)addr, (i64)len, advice, 0, 0, 0); }
static inline i64 xmprotect(void *addr, u64 len, i64 prot) { return sc(SYS_mprotect, (i64)addr, (i64)len, prot, 0, 0, 0); }
static inline u64 guest_ticks(void) { u64 v; __asm__ volatile("mrs %0, cntvct_el0" : "=r"(v)); return v; }
static inline u64 guest_ticks_per_second(void) { u64 v; __asm__ volatile("mrs %0, cntfrq_el0" : "=r"(v)); return v; }
