/* Memory page protections and guard pages, verified from EL0 against hardware MMU enforcement.
 * Cases (selected by argv[1]):
 *   ro_anon             write into PROT_READ anonymous mapping faults
 *   ro_data             write into ELF .rodata segment faults
 *   nx_heap             execute from PROT_READ|PROT_WRITE mmap page faults
 *   nx_stack            execute from stack faults
 *   wx_jit_ok           W^X transition RW -> RX executes generated code cleanly
 *   wx_jit_ro           W^X transition RW -> RX runs, then subsequent write faults
 *   guard_page          mprotect(..., PROT_NONE) guard page faults on access
 *   thread_guard        cloned thread overflowing onto its PROT_NONE guard page faults
 *   main_stack_overflow touching below the 8 MiB main stack faults
 *   syscall_efault      read()/write() against PROT_READ, .rodata, and PROT_NONE return -EFAULT,
 *                       and mprotect(PROT_NONE -> PROT_READ|PROT_WRITE) restores access
 */
#include "clone.h"

#define EFAULT 14

static const volatile unsigned int RODATA_WORD = 0x12345678u;

static int eq(const char *a, const char *b) {
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == 0 && *b == 0;
}

static void write_jit_ret42(unsigned int *code) {
    /* mov w0, #42 ; ret */
    code[0] = 0x52800540u;
    code[1] = 0xd65f03c0u;
    __asm__ volatile("dc cvau, %0\n dsb ish\n ic ivau, %0\n dsb ish\n isb\n" :: "r"(code) : "memory");
}

static void thread_hit_guard(struct thread *t) {
    volatile char *guard = (volatile char *)t->arg;
    /* Touching own valid stack page works; touching the PROT_NONE guard page must fault. */
    volatile char local = 7;
    if (local != 7) {
        xexit(41);
    }
    *guard = 1;
    xexit(42);
}

static i64 spawn_on(int i, void *stack_top, void (*fn)(struct thread *), u64 arg) {
    struct thread *t = &threads[i];
    t->arg = arg;
    register i64 x8 __asm__("x8") = SYS_clone;
    register i64 x0 __asm__("x0") = (i64)CLONE_GLIBC;
    register i64 x1 __asm__("x1") = (i64)stack_top;
    register i64 x2 __asm__("x2") = (i64)&t->tid;
    register i64 x3 __asm__("x3") = 0;
    register i64 x4 __asm__("x4") = (i64)&t->tid;
    register i64 x10 __asm__("x10") = (i64)fn;
    register i64 x11 __asm__("x11") = (i64)t;
    __asm__ volatile(
        "svc #0\n"
        "cbnz x0, 1f\n"
        "mov x0, x11\n"
        "blr x10\n"
        "mov x0, #0\n"
        "mov x8, #93\n"
        "svc #0\n"
        "brk #1\n"
        "1:\n"
        : "+r"(x0)
        : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x10), "r"(x11)
        : "memory", "x30");
    return x0;
}

void c_main(i64 argc, char **argv) {
    const char *mode = argc > 1 ? argv[1] : "";

    if (eq(mode, "ro_anon")) {
        i64 p = xmmap(4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0) xexit(10);
        volatile unsigned char *b = (volatile unsigned char *)p;
        if (b[0] != 0) xexit(11);
        b[0] = 9; /* must fault */
        xexit(12);
    }

    if (eq(mode, "ro_data")) {
        volatile unsigned int *p = (volatile unsigned int *)&RODATA_WORD;
        if (*p != 0x12345678u) xexit(13);
        *p = 0xdeadbeefu; /* must fault */
        xexit(14);
    }

    if (eq(mode, "nx_heap")) {
        i64 p = xmmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0) xexit(15);
        write_jit_ret42((unsigned int *)p);
        int (*fn)(void) = (int (*)(void))p;
        int r = fn(); /* must fault */
        xexit(r == 42 ? 16 : 17);
    }

    if (eq(mode, "nx_stack")) {
        unsigned int code[4] __attribute__((aligned(16)));
        write_jit_ret42(code);
        int (*fn)(void) = (int (*)(void))code;
        int r = fn(); /* must fault */
        xexit(r == 42 ? 18 : 19);
    }

    if (eq(mode, "wx_jit_ok") || eq(mode, "wx_jit_ro")) {
        i64 p = xmmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0) xexit(20);
        write_jit_ret42((unsigned int *)p);
        if (xmprotect((void *)p, 4096, PROT_READ | PROT_EXEC) != 0) xexit(21);
        int (*fn)(void) = (int (*)(void))p;
        if (fn() != 42) xexit(22);
        if (eq(mode, "wx_jit_ok")) {
            put("jit=42\n");
            xexit(0);
        }
        /* Must fault now that the page is RX and not writable. */
        *(volatile unsigned int *)p = 0u;
        xexit(23);
    }

    if (eq(mode, "guard_page")) {
        i64 p = xmmap(8192, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0) xexit(24);
        if (xmprotect((void *)p, 4096, PROT_NONE) != 0) xexit(25);
        volatile unsigned char *ok = (volatile unsigned char *)(p + 4096);
        *ok = 55;
        if (*ok != 55) xexit(26);
        volatile unsigned char *guard = (volatile unsigned char *)p;
        *guard = 1; /* must fault */
        xexit(27);
    }

    if (eq(mode, "thread_guard")) {
        /* 4 KiB PROT_NONE guard page immediately below a 16 KiB thread stack. */
        i64 base = xmmap(5 * 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (base < 0) xexit(28);
        if (xmprotect((void *)base, 4096, PROT_NONE) != 0) xexit(29);
        if (spawn_on(0, (void *)(base + 5 * 4096), thread_hit_guard, (u64)base) < 0) xexit(30);
        join(0);
        xexit(31);
    }

    if (eq(mode, "main_stack_overflow")) {
        u64 cur_sp;
        __asm__ volatile("mov %0, sp" : "=r"(cur_sp));
        /* 9 MiB below current sp lands in the unmapped gap below the 8 MiB main stack window. */
        volatile char *below = (volatile char *)(cur_sp - (9UL << 20));
        *below = 2; /* must fault */
        xexit(32);
    }

    if (eq(mode, "syscall_efault")) {
        i64 fd = xopen(AT_FDCWD, "README.md", O_RDONLY);
        if (fd < 0) xexit(50);

        i64 ro = xmmap(4096, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (ro < 0) xexit(51);
        if (xread(fd, (void *)ro, 4) != -EFAULT) xexit(52);

        if (xread(fd, (void *)&RODATA_WORD, 4) != -EFAULT) xexit(53);

        i64 none = xmmap(4096, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (none < 0) xexit(54);
        if (xread(fd, (void *)none, 4) != -EFAULT) xexit(55);
        if (xwrite(1, (const void *)none, 4) != -EFAULT) xexit(56);

        /* Write to a page, hide it with PROT_NONE, restore with PROT_READ|PROT_WRITE:
         * backing bytes must be preserved across the transition. */
        i64 keep = xmmap(4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (keep < 0) xexit(57);
        *(volatile unsigned int *)keep = 0xcafebabeu;
        if (xmprotect((void *)keep, 4096, PROT_NONE) != 0) xexit(58);
        if (xread(fd, (void *)keep, 4) != -EFAULT) xexit(59);
        if (xmprotect((void *)keep, 4096, PROT_READ | PROT_WRITE) != 0) xexit(60);
        if (*(volatile unsigned int *)keep != 0xcafebabeu) xexit(61);

        xclose(fd);
        put("efault ok\n");
        xexit(0);
    }

    xexit(99);
}
