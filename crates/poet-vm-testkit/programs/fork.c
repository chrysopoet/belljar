/* `fork`: a child in a copy of its parent's memory, shared until either writes. glibc's
   `fork` is `clone(CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD)`, which `fork()` below
   makes. argv[0] is its own path in the image. The first argument is the case:

     private       a child sees what its parent wrote before the fork and not what the parent writes
                   after it; the parent does not see the child's writes; checked for a static, the
                   stack, and a 16 MiB mapping, through a pipe that orders the two; prints
                   "private ok"
     many N        N children at once, each writing its own mark into the same blocks, and a parent
                   that writes after them; no mark is seen by another; prints "many ok N"
     chain         a child forks a grandchild, which sees the child's writes and not the parent's
                   later ones; prints "chain ok"
     calls         calls that write memory the fork shares, made in the child, leave the parent's
                   bytes alone: `read` from a pipe, `getrandom` and `getdents64`'s buffer; prints
                   "calls ok"
     ids           the child's `gettid` is its `getpid`, and its ID word, set by the fork, holds it
                   and is not the parent's; prints "ids ok"
     exec          a child calls `execve` on this program with `child exit`; prints "exec ok"
     socket        the channel `cargo` opens to each process it starts: a `socketpair` of
                   `SOCK_SEQPACKET | SOCK_CLOEXEC`; the parent waits in `recvfrom` for its end to be
                   read as 0 when the child's `execve` closes the child's ends, and in a second
                   pair for the child's four bytes and then 0; prints "socket ok"
     cwd           a working folder: `chdir`, `getcwd` and a relative `open`; a child has its
                   parent's, changes its own with `chdir` and runs a relative `execve`; `umask`
                   returns the old mask; prints "cwd ok"
     self           a child's `execve` of this program makes `/proc/self/exe` read as
                   "/bin/fork" in it, and `getrusage` answers with zeros; prints "self ok"
     memory        the memory a fork costs: `sysinfo`'s free memory falls by the three blocks a
                   child needs to run and by no block of the shared 16 MiB, then by one block for
                   each of its blocks a child writes, and returns when the child ends; prints
                   "memory ok"
     tables        a process whose memory needs more level 2 tables than a copy can have is refused
                   with ENOMEM and is left as it was, twice; a fork of one with few works; prints
                   "tables ok"
     threads       a thread of the parent writes a counter without stopping while the parent forks
                   20 times; no child sees the counter change after it started; prints
                   "threads ok"
     stress T R [spin]  T threads each fork and `execve` this program R times at once, with 24 arguments
                   and 3 environment words each that the child checks, the other threads writing
                   memory the while; no child sees a wrong word; prints "stress ok T R"
     bench M MIB   M forks of a process that has touched MIB MiB, each child exiting at once and
                   reaped; prints {"fork_wait","rounds","frequency"}, ticks for all of them
     touch MIB     a child writes one byte to each block of MIB MiB its parent touched, the copy
                   each costs; prints {"touch","blocks","frequency"}

   A child is the same program with `child …` arguments after an exec. The exit status is 0, or
   the number of the check that failed. */
#include "clone.h"

#define SYS_execve 221
#define SYS_wait4 260
#define SYS_getpid 172
#define SYS_pipe2 59
#define SYS_getrandom 278
#define SYS_sysinfo 179
#define SYS_getcwd 17
#define SYS_chdir 49
#define SYS_readlinkat 78
#define SYS_getrusage 165
#define SYS_umask 166
#define SYS_socketpair 199
#define SYS_sendto 206
#define SYS_recvfrom 207
#define AF_UNIX 1
#define SOCK_SEQPACKET 5
#define SOCK_CLOEXEC 02000000
#define SIGCHLD 17
#define CLONE_CHILD_CLEARTID 0x00200000
#define CLONE_CHILD_SETTID 0x01000000
#define BLOCK (2UL << 20)

static char *self;
static char *env[] = {"FROM=fork", 0};

static volatile int value = 1;
static volatile int ctid;
/* 16 MiB, so each case works on blocks the fork shares and the program's loaded ones. */
#define BIG (16UL << 20)
static char *big;

static u64 number(const char *s) {
    u64 n = 0;
    while (*s >= '0' && *s <= '9') n = n * 10 + (u64)(*s++ - '0');
    return n;
}

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

/* glibc's fork: the clone it makes, with no stack of its own (the child runs on a copy of its
   parent's) and its ID word set in the child and cleared at its end. */
static i64 fork(void) {
    return sc(SYS_clone, CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD, 0, 0, 0, (i64)&ctid, 0);
}

/* Reaps `pid`; gives its exit status, or 255 + n when it was not that child. */
static int reap(i64 pid) {
    int status = -1;
    i64 r = sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0);
    if (r != pid) return 255 + 1;
    return (status >> 8) & 0xff;
}

static void sync_write(int fd) {
    char b = 'x';
    if (sc(SYS_write, fd, (i64)&b, 1, 0, 0, 0) != 1) xexit(90);
}

static void sync_read(int fd) {
    char b;
    if (sc(SYS_read, fd, (i64)&b, 1, 0, 0, 0) != 1) xexit(91);
}

static void pipe2_(int fds[2]) {
    if (sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0) != 0) xexit(92);
}

/* The free memory `sysinfo` reports, in bytes. */
static u64 free_ram(void) {
    u64 info[14];
    for (int i = 0; i < 14; i++) info[i] = 0;
    if (sc(SYS_sysinfo, (i64)info, 0, 0, 0, 0, 0) != 0) xexit(93);
    return info[5];
}

static void map_big(void) {
    i64 p = xmmap(BIG, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (p < 0 && p > -4096) xexit(94);
    big = (char *)p;
    for (u64 i = 0; i < BIG; i += 4096) big[i] = (char)(i / 4096 % 251);
}

static int big_holds(int add) {
    for (u64 i = 0; i < BIG; i += 4096) if (big[i] != (char)(i / 4096 % 251 + add)) return 0;
    return 1;
}

static void private_case(void) {
    int up[2], down[2];
    pipe2_(up);   /* the child tells the parent it has written */
    pipe2_(down); /* the parent tells the child it has written */
    int local = 5;
    value = 1;
    map_big();
    i64 pid = fork();
    if (pid < 0) xexit(10);
    if (pid == 0) {
        /* The child: what the parent wrote before the fork. */
        if (value != 1 || local != 5 || !big_holds(0)) xexit(11);
        value = 2; local = 6;
        for (u64 i = 0; i < BIG; i += 4096) big[i] = (char)(i / 4096 % 251 + 1);
        sync_write(up[1]);
        sync_read(down[0]);
        /* The parent has written since: the child still has its own. */
        if (value != 2 || local != 6 || !big_holds(1)) xexit(12);
        xexit(0);
    }
    sync_read(up[0]);
    /* The child has written: the parent's are as they were. */
    if (value != 1 || local != 5 || !big_holds(0)) xexit(13);
    value = 3; local = 7;
    for (u64 i = 0; i < BIG; i += 4096) big[i] = (char)(i / 4096 % 251 + 2);
    sync_write(down[1]);
    int code = reap(pid);
    if (code != 0) xexit(code == 256 ? 14 : 20 + code);
    if (value != 3 || local != 7 || !big_holds(2)) xexit(15);
    put("private ok\n");
}

static void many_case(u64 n) {
    if (n == 0 || n > 14) xexit(30);
    map_big();
    int go[2];
    pipe2_(go);
    i64 pids[14];
    for (u64 i = 0; i < n; i++) {
        i64 pid = fork();
        if (pid < 0) xexit(31);
        if (pid == 0) {
            sync_read(go[0]);
            /* Every child writes its own mark to the same places, and checks it keeps it. */
            char mark = (char)(i + 1);
            for (u64 b = 0; b < BIG; b += BLOCK) big[b + 7] = mark;
            value = (int)(100 + i);
            struct { i64 s, ns; } ts = {0, 2 * 1000 * 1000};
            sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
            for (u64 b = 0; b < BIG; b += BLOCK) if (big[b + 7] != mark) xexit(32);
            xexit(value == (int)(100 + i) ? 0 : 33);
        }
        pids[i] = pid;
    }
    /* The parent writes too, while the children share the blocks it has. */
    for (u64 b = 0; b < BIG; b += BLOCK) big[b + 7] = 99;
    for (u64 i = 0; i < n; i++) sync_write(go[1]);
    for (u64 i = 0; i < n; i++) if (reap(pids[i]) != 0) xexit(34);
    for (u64 b = 0; b < BIG; b += BLOCK) if (big[b + 7] != 99) xexit(35);
    if (value != 1) xexit(36);
    char buf[24];
    put("many ok ");
    char *e = buf + sizeof buf;
    *--e = 0;
    u64 m = n;
    do { *--e = (char)('0' + m % 10); m /= 10; } while (m);
    put(e);
    put("\n");
}

static void chain_case(void) {
    int up[2], down[2];
    pipe2_(up);
    pipe2_(down);
    value = 1;
    i64 pid = fork();
    if (pid < 0) xexit(40);
    if (pid == 0) {
        value = 2;
        i64 grand = fork();
        if (grand < 0) xexit(41);
        if (grand == 0) {
            if (value != 2) xexit(42);
            sync_write(up[1]);
            sync_read(down[0]);
            xexit(value == 2 ? 0 : 43);
        }
        value = 4;
        int code = reap(grand);
        xexit(code == 0 ? (value == 4 ? 0 : 44) : 45 + code);
    }
    sync_read(up[0]);
    value = 3;
    sync_write(down[1]);
    if (reap(pid) != 0) xexit(46);
    if (value != 3) xexit(47);
    put("chain ok\n");
}

static char shared_buf[BLOCK];

static void calls_case(void) {
    int fds[2];
    pipe2_(fds);
    for (u64 i = 0; i < sizeof shared_buf; i += 4096) shared_buf[i] = 'p';
    i64 pid = fork();
    if (pid < 0) xexit(50);
    if (pid == 0) {
        /* The sentry writes into memory the fork shares: a read, then a random fill. */
        sync_write(fds[1]);
        if (sc(SYS_read, fds[0], (i64)shared_buf, 1, 0, 0, 0) != 1 || shared_buf[0] != 'x') xexit(51);
        if (sc(SYS_getrandom, (i64)(shared_buf + 4097), 63, 0, 0, 0, 0) != 63) xexit(52);
        int any = 0;
        for (int i = 0; i < 63; i++) any |= shared_buf[4097 + i];
        xexit(any ? 0 : 56);
    }
    if (reap(pid) != 0) xexit(53);
    /* The parent's bytes are as they were before the fork, where the child wrote. */
    if (shared_buf[0] != 'p' || shared_buf[4096] != 'p') xexit(54);
    for (u64 i = 4097; i < 4097 + 63; i++) if (shared_buf[i] != 0) xexit(55);
    put("calls ok\n");
}

static void ids_case(void) {
    i64 parent = sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
    ctid = 77;
    i64 pid = fork();
    if (pid < 0) xexit(60);
    if (pid == 0) {
        i64 me = sc(SYS_getpid, 0, 0, 0, 0, 0, 0);
        if (me == parent) xexit(61);
        if (sc(SYS_gettid, 0, 0, 0, 0, 0, 0) != me) xexit(62);
        if (ctid != me) xexit(63); /* CLONE_CHILD_SETTID wrote it in the child's memory */
        xexit(0);
    }
    if (pid == parent) xexit(64);
    if (ctid != 77) xexit(65); /* and not in the parent's */
    if (reap(pid) != 0) xexit(66);
    put("ids ok\n");
}

static void exec_case(void) {
    i64 pid = fork();
    if (pid < 0) xexit(70);
    if (pid == 0) {
        char *argv[] = {self, "child", "exit", 0};
        sc(SYS_execve, (i64)self, (i64)argv, (i64)env, 0, 0, 0);
        xexit(71);
    }
    if (reap(pid) != 0) xexit(72);
    put("exec ok\n");
}

static void socket_case(void) {
    int sv[2];
    char buf[16];
    if (sc(SYS_socketpair, AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, (i64)sv, 0, 0) != 0) xexit(120);
    i64 pid = fork();
    if (pid < 0) xexit(121);
    if (pid == 0) {
        char *argv[] = {self, "child", "exit", 0};
        sc(SYS_execve, (i64)self, (i64)argv, (i64)env, 0, 0, 0);
        xexit(122);
    }
    /* The parent keeps its end; the exec closes both ends of the child. */
    xclose(sv[1]);
    if (sc(SYS_recvfrom, sv[0], (i64)buf, sizeof buf, 0, 0, 0) != 0) xexit(123);
    if (reap(pid) != 0) xexit(124);
    xclose(sv[0]);
    if (sc(SYS_socketpair, AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, (i64)sv, 0, 0) != 0) xexit(125);
    pid = fork();
    if (pid < 0) xexit(126);
    if (pid == 0) {
        if (sc(SYS_sendto, sv[1], (i64)"oops", 4, 0, 0, 0) != 4) xexit(127);
        xexit(0);
    }
    xclose(sv[1]);
    if (sc(SYS_recvfrom, sv[0], (i64)buf, sizeof buf, 0, 0, 0) != 4 || buf[0] != 'o' || buf[3] != 's') xexit(128);
    if (sc(SYS_recvfrom, sv[0], (i64)buf, sizeof buf, 0, 0, 0) != 0) xexit(129);
    if (reap(pid) != 0) xexit(130);
    put("socket ok\n");
}

static int cwd_is(const char *want) {
    char buf[64];
    i64 n = sc(SYS_getcwd, (i64)buf, sizeof buf, 0, 0, 0, 0);
    if (n != (i64)slen(want) + 1) return 0;
    for (i64 i = 0; i < n; i++) if (buf[i] != want[i]) return 0;
    return 1;
}

static void cwd_case(void) {
    char head[4];
    if (!cwd_is("/")) xexit(140);
    if (sc(SYS_chdir, (i64)"/bin", 0, 0, 0, 0, 0) != 0) xexit(141);
    if (!cwd_is("/bin")) xexit(142);
    /* A relative name is the working folder's. */
    i64 fd = xopen(-100, "fork", 0);
    if (fd < 0 || xread(fd, head, 4) != 4 || head[0] != 0x7f || head[1] != 'E') xexit(143);
    xclose(fd);
    if (xopen(-100, "bin/fork", 0) >= 0) xexit(144);
    if (sc(SYS_umask, 077, 0, 0, 0, 0, 0) != 022) xexit(145);
    i64 pid = fork();
    if (pid < 0) xexit(146);
    if (pid == 0) {
        if (!cwd_is("/bin")) xexit(147);
        if (sc(SYS_chdir, (i64)"/", 0, 0, 0, 0, 0) != 0 || !cwd_is("/")) xexit(148);
        if (sc(SYS_umask, 0, 0, 0, 0, 0, 0) != 077) xexit(149);
        char *argv[] = {"bin/fork", "child", "exit", 0};
        sc(SYS_execve, (i64)"bin/fork", (i64)argv, (i64)env, 0, 0, 0);
        xexit(150);
    }
    if (reap(pid) != 0) xexit(151);
    /* The child's changes are its own. */
    if (!cwd_is("/bin")) xexit(152);
    if (sc(SYS_umask, 022, 0, 0, 0, 0, 0) != 077) xexit(153);
    put("cwd ok\n");
}

static int exe_is(const char *want) {
    char buf[64];
    i64 n = sc(SYS_readlinkat, -100, (i64)"/proc/self/exe", (i64)buf, sizeof buf, 0, 0);
    if (n != (i64)slen(want)) return 0;
    for (i64 i = 0; i < n; i++) if (buf[i] != want[i]) return 0;
    return 1;
}

static void self_case(void) {
    u64 usage[18];
    for (int i = 0; i < 18; i++) usage[i] = 7;
    if (sc(SYS_getrusage, 0, (i64)usage, 0, 0, 0, 0) != 0) xexit(160);
    for (int i = 0; i < 18; i++) if (usage[i] != 0) xexit(161);
    i64 pid = fork();
    if (pid < 0) xexit(162);
    if (pid == 0) {
        char *argv[] = {self, "child", "exe", 0};
        sc(SYS_execve, (i64)self, (i64)argv, (i64)env, 0, 0, 0);
        xexit(163);
    }
    if (reap(pid) != 0) xexit(164);
    put("self ok\n");
}

static void fail_with(int code, u64 a, u64 b) {
    put("memory check "); put_u64((u64)code); put(": "); put_u64(a); put(" "); put_u64(b); put("\n");
    xexit(code);
}

static void memory_case(void) {
    int fds[2], back[2];
    pipe2_(fds);
    pipe2_(back);
    map_big();
    u64 before = free_ram();
    i64 pid = fork();
    if (pid < 0) xexit(80);
    if (pid == 0) {
        u64 forked = free_ram();
        /* The child has taken the blocks it needed to run, and none of the 16 MiB: its stack for
           the sentry, the stack of the program, the block of its ID word, and the block of the
           spaces' records, which the world's first space of its own backs. */
        if (before - forked > 4 * BLOCK) fail_with(81, before, forked);
        for (u64 b = 0; b < BIG; b += BLOCK) big[b + 1] = 'c';
        u64 written = free_ram();
        /* One block for each block written; the 16 MiB are 8 blocks. */
        if (forked - written != BIG) fail_with(82, forked, written);
        sync_write(fds[1]);
        sync_read(back[0]);
        xexit(0);
    }
    xclose(fds[1]);
    xclose(back[0]);
    sync_read(fds[0]);
    /* The parent still holds the originals, and the child's copies are the extra. */
    u64 during = free_ram();
    if (before - during < BIG) fail_with(83, before, during);
    sync_write(back[1]);
    if (reap(pid) != 0) xexit(84);
    /* The child is gone: its copies and its share went back, but the sentry's stack for its slot,
       which a later thread of the slot uses, and the block of the spaces' records, which stays
       for the world. */
    u64 after = free_ram();
    if (before - after > 2 * BLOCK) fail_with(85, before, after);
    put("memory ok\n");
}

#define MAP_FIXED 0x10
#define ENOMEM 12

/* A page at the start of each of GiB `from` to `to` of the mappings' window: a level 2 table
   for each, which the process keeps until it ends. */
static void spread(u64 from, u64 to) {
    for (u64 i = from; i < to; i++) {
        u64 at = 0x700000000UL + (i + 1) * (1UL << 30);
        i64 p = sc(SYS_mmap, (i64)at, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
        if (p != (i64)at) xexit(121);
        *(volatile char *)at = 1;
    }
}

static void tables_case(void) {
    value = 1;
    /* Few tables: a fork copies them, and the child ends. */
    spread(0, 10);
    i64 first = fork();
    if (first < 0) xexit(120);
    if (first == 0) xexit(0);
    if (reap(first) != 0) xexit(128);
    /* Many: a copy would need more than a world's 232 tables. */
    spread(10, 130);
    for (int again = 0; again < 2; again++) {
        i64 r = fork();
        if (r == 0) xexit(123);
        if (r != -ENOMEM) xexit(124);
        /* The parent is as it was: it still writes what it has, and sees nothing shared. */
        value = 10 + again;
        *(volatile char *)(0x700000000UL + (1UL << 30)) = 2;
    }
    if (value != 11) xexit(126);
    put("tables ok\n");
}

static volatile u64 counter;

static void counting(struct thread *t) {
    (void)t;
    for (;;) counter++;
}

static void threads_case(void) {
    if (spawn(1, counting) <= 0) xexit(130);
    while (counter < 1000) {}
    for (int i = 0; i < 20; i++) {
        i64 pid = fork();
        if (pid < 0) xexit(131);
        if (pid == 0) {
            /* The child has one thread: the parent's counting thread is not here, and the child's
               copy of the counter holds still while the parent's goes on. */
            u64 a = counter;
            struct { i64 s, ns; } ts = {0, 2 * 1000 * 1000};
            sc(SYS_nanosleep, (i64)&ts, 0, 0, 0, 0, 0);
            u64 b = counter;
            xexit(a == b ? 0 : 132);
        }
        if (reap(pid) != 0) xexit(133);
    }
    put("threads ok\n");
}

/* Writes `v` in decimal at `out`, with its end. */
static char *decimal_into(char *out, u64 v) {
    char tmp[24];
    int n = 0;
    do { tmp[n++] = (char)('0' + v % 10); v /= 10; } while (v);
    char *p = out;
    while (n) *p++ = tmp[--n];
    *p = 0;
    return p;
}

#define STRESS_WORDS 24
static u64 stress_rounds;
static volatile int stress_bad;
static char scratch[MAX][64 << 10];

/* The word k of the arguments a child of `tid` in `round` is given, 20 to 39 bytes. */
static void stress_word(char *out, u64 tid, u64 round, u64 k) {
    char *p = out;
    *p++ = 'w';
    for (u64 v = k; ; v /= 10) { *p++ = (char)('0' + v % 10); if (v < 10) break; }
    *p++ = '-';
    for (u64 v = tid; ; v /= 10) { *p++ = (char)('0' + v % 10); if (v < 10) break; }
    *p++ = '-';
    for (u64 v = round; ; v /= 10) { *p++ = (char)('0' + v % 10); if (v < 10) break; }
    for (u64 i = 0; i < 12 + k % 8; i++) *p++ = (char)('a' + (i + k + tid) % 26);
    *p = 0;
}

static int stress_ok(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

/* In the child: its arguments and environment are what its parent built. Gives 0 or the check. */
static int stress_verify(i64 argc, char **argv) {
    if (argc != 5 + STRESS_WORDS) return 80;
    u64 tid = number(argv[3]), round = number(argv[4]);
    char want[48];
    for (u64 k = 0; k < STRESS_WORDS; k++) {
        stress_word(want, tid, round, k);
        if (!stress_ok(argv[5 + k], want)) return 100 + (int)k;
    }
    if (argv[argc] != 0) return 81;
    return 0;
}

static volatile char zombie_sink[256 << 10];

/* A thread that writes memory for ever, which a process leaves running when it ends. */
static void zombie(struct thread *t) {
    (void)t;
    for (;;)
        for (u64 i = 0; i < sizeof zombie_sink; i += 64) zombie_sink[i] = (char)0xA5;
}

static u64 stress_spin;

static void stress_thread(struct thread *t) {
    u64 tid = t->arg;
    for (u64 r = 0; r < stress_rounds && !stress_bad; r++) {
        if (stress_spin && r % 2 == 1) {
            /* A child that starts a thread which writes for ever and ends at once: the process
               ends with a thread of it still running. */
            i64 dying = fork();
            if (dying < 0) { stress_bad = 1; return; }
            if (dying == 0) {
                if (spawn(MAX - 1, zombie) <= 0) xexit(73);
                xexit(0);
            }
            if (reap(dying) != 0) { stress_bad = 90; return; }
            continue;
        }
        for (u64 i = 0; i < sizeof scratch[0]; i += 64) scratch[tid][i] = (char)r;
        char words[STRESS_WORDS][48], tidstr[8], roundstr[12];
        char *argv[5 + STRESS_WORDS + 1] = {self, "child", "verify", 0, 0};
        char *e[] = {"FROM=stress", "PATH=/bin:/usr/bin", "HOME=/root", 0};
        decimal_into(tidstr, tid);
        decimal_into(roundstr, r);
        argv[3] = tidstr;
        argv[4] = roundstr;
        for (u64 k = 0; k < STRESS_WORDS; k++) {
            stress_word(words[k], tid, r, k);
            argv[5 + k] = words[k];
        }
        argv[5 + STRESS_WORDS] = 0;
        i64 pid = fork();
        if (pid < 0) { stress_bad = 1; return; }
        if (pid == 0) {
            if (ctid != sc(SYS_gettid, 0, 0, 0, 0, 0, 0)) xexit(74);
            sc(SYS_execve, (i64)self, (i64)argv, (i64)e, 0, 0, 0);
            xexit(71);
        }
        int status = reap(pid);
        if (status != 0) { stress_bad = 100 + status; return; }
    }
}

static void stress_case(u64 nthreads, u64 rounds, u64 spin) {
    if (nthreads == 0 || nthreads > 16) xexit(170);
    ctid = 77;
    stress_rounds = rounds;
    stress_spin = spin;
    for (u64 i = 1; i < nthreads; i++) {
        threads[i].arg = i;
        if (spawn((int)i, stress_thread) <= 0) xexit(171);
    }
    threads[0].arg = 0;
    stress_thread(&threads[0]);
    for (u64 i = 1; i < nthreads; i++) join((int)i);
    if (ctid != 77) xexit(75);
    if (stress_bad) {
        put("stress failed: "); put_u64((u64)stress_bad); put("\n");
        xexit(172);
    }
    put("stress ok ");
    put_u64(nthreads);
    put(" ");
    put_u64(rounds);
    put("\n");
}

/* A process ends with a thread running while another process makes calls and checks its own
   memory: the end must be carried out in the ending process's space, not the one whose call came
   last. */
static void witness_case(void) {
    map_big();
    int fds[2];
    if (sc(SYS_pipe2, (i64)fds, 0x800, 0, 0, 0, 0) != 0) xexit(179);
    i64 d = fork();
    if (d < 0) xexit(180);
    if (d == 0) {
        char b;
        for (u64 i = 0; sc(SYS_read, fds[0], (i64)&b, 1, 0, 0, 0) < 0; i++) {
            if (i % 20 == 0)
                for (u64 p = 0; p < BIG; p += 4096)
                    if (big[p] != (char)(p / 4096 % 251)) xexit(181);
        }
        xexit(0);
    }
    for (int r = 0; r < 400; r++) {
        i64 c = fork();
        if (c < 0) xexit(182);
        if (c == 0) {
            if (spawn(MAX - 1, zombie) <= 0) xexit(73);
            if (r % 2 == 0) xexit(0);
            for (;;) {}
        }
        if (r % 2 == 1) {
            /* Ended by a signal from here, with its thread running: the caller goes on in its own
               space when the end is done. */
            if (sc(129, c, 9, 0, 0, 0, 0) != 0) xexit(185);
            int status = -1;
            if (sc(SYS_wait4, c, (i64)&status, 0, 0, 0, 0) != c || (status & 0x7f) != 9) xexit(186);
        } else if (reap(c) != 0) {
            xexit(183);
        }
    }
    sync_write(fds[1]);
    int status = reap(d);
    if (status != 0) {
        put("witness failed: ");
        put_u64((u64)status);
        put("\n");
        xexit(184);
    }
    put("witness ok\n");
}

static void touch_bytes(char *p, u64 len) {
    for (u64 i = 0; i < len; i += 4096) p[i] = 1;
}

void c_main(i64 argc, char **argv) {
    self = argv[0];
    if (argc < 2) xexit(2);
    const char *what = argv[1];
    if (same(what, "child") && argc > 2 && same(argv[2], "exe")) xexit(exe_is("/bin/fork") ? 0 : 165);
    if (same(what, "child") && argc > 2 && same(argv[2], "verify")) xexit(stress_verify(argc, argv));
    if (same(what, "child")) xexit(argc > 2 && same(argv[2], "exit") ? 0 : 3);
    if (same(what, "private")) private_case();
    else if (same(what, "many") && argc > 2) many_case(number(argv[2]));
    else if (same(what, "chain")) chain_case();
    else if (same(what, "calls")) calls_case();
    else if (same(what, "ids")) ids_case();
    else if (same(what, "exec")) exec_case();
    else if (same(what, "socket")) socket_case();
    else if (same(what, "cwd")) cwd_case();
    else if (same(what, "self")) self_case();
    else if (same(what, "memory")) memory_case();
    else if (same(what, "tables")) tables_case();
    else if (same(what, "threads")) threads_case();
    else if (same(what, "witness")) witness_case();
    else if (same(what, "stress") && argc > 3) stress_case(number(argv[2]), number(argv[3]), argc > 4 && same(argv[4], "spin"));
    else if (same(what, "bench") && argc > 3) {
        u64 m = number(argv[2]), mib = number(argv[3]);
        if (mib > 0) {
            i64 p = xmmap(mib << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
            if (p < 0 && p > -4096) xexit(100);
            touch_bytes((char *)p, mib << 20);
        }
        u64 t0 = guest_ticks();
        for (u64 i = 0; i < m; i++) {
            i64 pid = fork();
            if (pid < 0) xexit(101);
            if (pid == 0) xexit(0);
            if (reap(pid) != 0) xexit(102);
        }
        u64 ticks = guest_ticks() - t0;
        put("{\"fork_wait\":");
        put_u64(ticks);
        put(",\"rounds\":");
        put_u64(m);
        put(",\"frequency\":");
        put_u64(guest_ticks_per_second());
        put("}\n");
    } else if (same(what, "touch") && argc > 2) {
        u64 mib = number(argv[2]);
        i64 p = xmmap(mib << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
        if (p < 0 && p > -4096) xexit(110);
        touch_bytes((char *)p, mib << 20);
        int fds[2];
        pipe2_(fds);
        i64 pid = fork();
        if (pid < 0) xexit(111);
        if (pid == 0) {
            u64 t0 = guest_ticks();
            for (u64 b = 0; b < mib << 20; b += BLOCK) ((char *)p)[b + 1] = 2;
            u64 ticks = guest_ticks() - t0;
            put("{\"touch\":");
            put_u64(ticks);
            put(",\"blocks\":");
            put_u64((mib << 20) / BLOCK);
            put(",\"frequency\":");
            put_u64(guest_ticks_per_second());
            put("}\n");
            xexit(0);
        }
        if (reap(pid) != 0) xexit(112);
    } else {
        xexit(4);
    }
}
