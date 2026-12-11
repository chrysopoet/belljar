/* The registers a program starts with, and a world's residue in them (ADR 0036). Reads every
   general register, v0 to v31, TPIDR_EL0, FPCR and FPSR before anything uses them, and prints which
   are not zero as JSON: {"x":MASK,"v":MASK,"tpidr":N,"fpcr":N,"fpsr":N}, a bit per register.

     regs_at_start          prints what it found
     regs_at_start fill     also fills v0 to v31, TPIDR_EL0 and FPCR with a marker before it ends,
                            so a world after it on the same platform shows whether they were kept

   With an argument `thread`, it also starts a thread after filling v0 to v31 and prints the
   thread's v mask as "tv": a thread starts with its parent's SIMD registers, as on Linux. */
#define OWN_START
#include "clone.h"

/* Saved at _start: x0..x30 in 0..30, v0..v31 (low and high halves) in 32..95, tpidr 96, fpcr 97,
   fpsr 98. */
u64 saved[99] __attribute__((used));

__asm__(".arch armv8-a+simd\n"
        ".global _start\n_start:\n"
        "  stp x0, x1, [sp, #-16]!\n"
        "  adrp x0, saved\n  add x0, x0, :lo12:saved\n"
        "  ldp x1, x2, [sp], #16\n"
        "  str x1, [x0, #0]\n  str x2, [x0, #8]\n"
        ".irp i,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30\n"
        "  str x\\i, [x0, #(\\i * 8)]\n"
        ".endr\n"
        ".irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n"
        "  str q\\i, [x0, #(256 + \\i * 16)]\n"
        ".endr\n"
        "  mrs x1, tpidr_el0\n  str x1, [x0, #768]\n"
        "  mrs x1, fpcr\n  str x1, [x0, #776]\n"
        "  mrs x1, fpsr\n  str x1, [x0, #784]\n"
        "  mov x0, sp\n  bl c_start_regs\n  brk #0\n"
        ".global v_fill\nv_fill:\n"
        "  mov x1, x0\n"
        ".irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n"
        "  add x2, x1, #\\i\n  mov v\\i\\().d[0], x2\n  mov v\\i\\().d[1], x2\n"
        ".endr\n"
        "  ret\n"
        ".global v_mask\nv_mask:\n"
        "  mov x0, #0\n"
        ".irp i,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n"
        "  mov x1, v\\i\\().d[0]\n  mov x2, v\\i\\().d[1]\n  orr x1, x1, x2\n"
        "  cbz x1, 1f\n  mov x2, #1\n  lsl x2, x2, #\\i\n  orr x0, x0, x2\n1:\n"
        ".endr\n"
        "  ret\n"
        ".global fill_system\nfill_system:\n"
        "  msr tpidr_el0, x0\n"
        "  mov x1, #(3 << 22)\n  msr fpcr, x1\n"
        "  ret\n");
void v_fill(u64 seed);
u64 v_mask(void);
void fill_system(u64 tpidr);

static int fields;
static void field(const char *name, u64 v) {
    put(fields++ ? ",\"" : "{\"");
    put(name);
    put("\":");
    put_u64(v);
}

static volatile u64 thread_mask;
static void in_thread(struct thread *t) {
    (void)t;
    thread_mask = v_mask();
}

void c_start_regs(i64 *sp) {
    i64 argc = sp[0];
    char **argv = (char **)(sp + 1);
    u64 x = 0, v = 0;
    for (int i = 0; i <= 30; i++)
        if (saved[i]) x |= 1ul << i;
    for (int i = 0; i < 32; i++)
        if (saved[32 + 2 * i] | saved[33 + 2 * i]) v |= 1ul << i;
    field("x", x);
    field("v", v);
    field("tpidr", saved[96]);
    field("fpcr", saved[97]);
    field("fpsr", saved[98]);
    int fill = argc > 1 && argv[1][0] == 'f';
    int thread = argc > 1 && argv[1][0] == 't';
    if (thread) {
        v_fill(0x7a7a000000000100ul);
        if (spawn(0, in_thread) <= 0) xexit(3);
        join(0);
        field("tv", thread_mask);
    }
    put("}\n");
    if (fill) {
        v_fill(0x6b6b000000000100ul);
        fill_system(0x6b6b6b6b);
    }
    xexit(0);
}
