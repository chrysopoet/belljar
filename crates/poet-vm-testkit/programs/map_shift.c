/* A file mapping at an address the image's own mapping cannot show: the image's pages
   named in level 3 tables. The image holds /d/big.bin, BIG_LEN bytes, byte i being 'a' + i % 26,
   which starts on a page and whose last page is zero after it. The first argument is the case:

     shift     a fixed read-only mapping 0x11000 into a reserve, from offset 0x3000, two pages past
               the file's end, shows the file's bytes and zeros after; the free memory falls by at
               most two blocks (a table block and the last slot's block), where a copy costs six;
               prints "shift ok"
     write     a write to a page of a writable mapping copies that page: it reads back, a second
               mapping of the file still shows the file's byte, the free memory falls by at most a
               block for each slot written, and a `read` into a file page (the sentry's write)
               lands there and leaves the page's other bytes the file's; prints "write ok"
     unmap     a page unmapped and mapped again, a page mapped over, a page `madvise`d away and
               the whole mapping mapped over all read zero; the pages beside them stay the file's;
               prints "unmap ok"
     fork      a child sees its parent's write from before the fork; each side then sees only its
               own writes to the file's pages; prints "fork ok"
     stdout    26 bytes of a file page written to standard output, then 26 of a mapping at the
               image's address, then a newline: the host reads the image's bytes
     threads   8 threads read every page of a fresh mapping at once and write a page each in the
               same slot; each sees the file's bytes and its own write; prints "threads ok"
     reuse     three children in turn map, touch and write the file and end; the free memory after
               the second and the third is what it was after the first; prints "reuse ok"
     tables    508 one-page mappings of the file, each in a slot of its own, take 508 of the first
               table block's 512 tables; then the shifted mapping of `shift`, which needs 7, takes a
               new table block and is named, not copied: it shows the file, and the free memory
               falls by at most two blocks; prints "tables ok"
     copy      with a second thread running, a shared writable mapping of the file (a copy) made
               over a hole in a written mapping shows the file's bytes, not zeros: the zeroing the
               mapping asks for is done before the copy, not after the lock; prints
               "copy ok"
     exec      /d/code.bin holds `mov w0, #42; ret` at CODE_AT: mapped to run at a shifted address,
               and at the image's own address, the program calls it and it gives 42 both times;
               prints "exec ok"

   The exit status is 0, or the number of the check that failed. */
#include "clone.h"

#define SYS_pread64 67
#define O_RDWR 2
#define SYS_pipe2 59
#define SYS_wait4 260
#define SYS_sysinfo 179
#define SIGCHLD 17
#define MAP_FIXED 0x10
#define MAP_SHARED 0x01
#define BLOCK (2UL << 20)
#define PAGE 4096UL
#define BIG_LEN ((12UL << 20) + 100)
#define OFFSET 0x3000UL
#define SHIFT 0x11000UL
/* The mapping: from OFFSET to two pages past the file's last page. */
#define MAP_LEN (((BIG_LEN + PAGE - 1) / PAGE * PAGE) - OFFSET + 2 * PAGE)
#define PROT_EXEC 4
/* /d/code.bin: 64 KiB, its code at CODE_AT. */
#define CODE_LEN (64UL << 10)
#define CODE_AT 0x2000UL

static char pat(u64 i) { return (char)('a' + i % 26); }

static int same(const char *a, const char *b) {
    while (*a && *a == *b) a++, b++;
    return *a == *b;
}

static u64 free_ram(void) {
    u64 info[14];
    for (int i = 0; i < 14; i++) info[i] = 0;
    if (sc(SYS_sysinfo, (i64)info, 0, 0, 0, 0, 0) != 0) xexit(93);
    return info[5];
}

static i64 open_big(void) {
    i64 fd = xopen(AT_FDCWD, "/d/big.bin", O_RDONLY);
    if (fd < 0) xexit(90);
    return fd;
}

/* A reserve of 16 MiB, as a loader makes, and the file mapped SHIFT into it with `prot`. */
static char *map_shifted(i64 fd, i64 prot) {
    i64 reserve = xmmap(16UL << 20, 0, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (reserve < 0 && reserve > -4096) xexit(91);
    i64 at = sc(SYS_mmap, reserve + (i64)SHIFT, (i64)MAP_LEN, prot, MAP_PRIVATE | MAP_FIXED, fd, (i64)OFFSET);
    if (at != reserve + (i64)SHIFT) xexit(92);
    return (char *)at;
}

/* Whether the mapping at `m` shows the file from OFFSET, and zero after its end. */
static int shows_file(const char *m) {
    for (u64 i = 0; i < BIG_LEN - OFFSET; i++)
        if (m[i] != pat(OFFSET + i)) return 0;
    for (u64 i = BIG_LEN - OFFSET; i < MAP_LEN; i++)
        if (m[i] != 0) return 0;
    return 1;
}

static void shift(void) {
    i64 fd = open_big();
    u64 before = free_ram();
    char *m = map_shifted(fd, PROT_READ);
    if (!shows_file(m)) xexit(1);
    u64 after = free_ram();
    if (before - after > 2 * BLOCK) xexit(2);
    put("shift ok\n");
}

static void write_case(void) {
    i64 fd = open_big();
    char *m = map_shifted(fd, PROT_READ | PROT_WRITE);
    if (!shows_file(m)) xexit(1);
    u64 before = free_ram();
    u64 a = 5 * PAGE + 7, b = (5UL << 20) + 3;
    m[a] = 'Z';
    m[b] = 'Y';
    if (m[a] != 'Z' || m[b] != 'Y') xexit(2);
    if (m[a - 1] != pat(OFFSET + a - 1) || m[a + PAGE] != pat(OFFSET + a + PAGE)) xexit(3);
    if (before - free_ram() > 2 * BLOCK) xexit(4);
    i64 again = xmmap(BIG_LEN, PROT_READ, MAP_PRIVATE, fd);
    if (again < 0 && again > -4096) xexit(5);
    if (((char *)again)[OFFSET + a] != pat(OFFSET + a)) xexit(6);
    /* The sentry's own write: `read` from a pipe into a file page. */
    int fds[2];
    if (sc(SYS_pipe2, (i64)fds, 0, 0, 0, 0, 0) != 0) xexit(7);
    if (xwrite(fds[1], "0123456789ABCDEF", 16) != 16) xexit(8);
    u64 c = 7 * PAGE + 100;
    if (xread(fds[0], m + c, 16) != 16) xexit(9);
    for (int i = 0; i < 16; i++)
        if (m[c + i] != "0123456789ABCDEF"[i]) xexit(10);
    if (m[c - 1] != pat(OFFSET + c - 1) || m[c + 16] != pat(OFFSET + c + 16)) xexit(11);
    put("write ok\n");
}

static void unmap(void) {
    i64 fd = open_big();
    char *m = map_shifted(fd, PROT_READ);
    if (!shows_file(m)) xexit(1);
    if (xmunmap(m + 9 * PAGE, PAGE) != 0) xexit(2);
    i64 p = sc(SYS_mmap, (i64)(m + 9 * PAGE), PAGE, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (p != (i64)(m + 9 * PAGE)) xexit(3);
    p = sc(SYS_mmap, (i64)(m + 10 * PAGE), PAGE, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (p != (i64)(m + 10 * PAGE)) xexit(4);
    if (xmadvise(m + 11 * PAGE, PAGE, MADV_DONTNEED) != 0) xexit(5);
    for (u64 i = 9 * PAGE; i < 12 * PAGE; i++)
        if (m[i] != 0) xexit(6);
    if (m[9 * PAGE - 1] != pat(OFFSET + 9 * PAGE - 1) || m[12 * PAGE] != pat(OFFSET + 12 * PAGE)) xexit(7);
    m[10 * PAGE] = 'w';
    p = sc(SYS_mmap, (i64)m, (i64)MAP_LEN, PROT_READ, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
    if (p != (i64)m) xexit(8);
    for (u64 i = 0; i < MAP_LEN; i += 512)
        if (m[i] != 0) xexit(9);
    put("unmap ok\n");
}

static volatile int ctid;

static i64 fork(void) {
    return sc(SYS_clone, 0x01000000 | 0x00200000 | SIGCHLD, 0, 0, 0, (i64)&ctid, 0);
}

static int reap(i64 pid) {
    int status = -1;
    if (sc(SYS_wait4, pid, (i64)&status, 0, 0, 0, 0) != pid) return 256;
    return (status >> 8) & 0xff;
}

static void fork_case(void) {
    i64 fd = open_big();
    char *m = map_shifted(fd, PROT_READ | PROT_WRITE);
    u64 a = 3 * PAGE + 1, b = (3UL << 20) + 2 * PAGE + 5;
    m[a] = 'P';
    int up[2], down[2];
    if (sc(SYS_pipe2, (i64)up, 0, 0, 0, 0, 0) != 0 || sc(SYS_pipe2, (i64)down, 0, 0, 0, 0, 0) != 0) xexit(1);
    char x = 'x';
    i64 pid = fork();
    if (pid < 0) xexit(2);
    if (pid == 0) {
        if (m[a] != 'P') xexit(20);
        m[a] = 'C';
        m[b] = 'C';
        if (xwrite(up[1], &x, 1) != 1) xexit(21);
        if (xread(down[0], &x, 1) != 1) xexit(22);
        if (m[a] != 'C' || m[b] != 'C') xexit(23);
        xexit(0);
    }
    if (xread(up[0], &x, 1) != 1) xexit(3);
    if (m[a] != 'P' || m[b] != pat(OFFSET + b)) xexit(4);
    m[b] = 'Q';
    if (xwrite(down[1], &x, 1) != 1) xexit(5);
    int status = reap(pid);
    if (status != 0) xexit(status > 99 ? 99 : status);
    if (m[b] != 'Q' || m[a] != 'P') xexit(6);
    put("fork ok\n");
}

static void stdout_case(void) {
    i64 fd = open_big();
    char *m = map_shifted(fd, PROT_READ);
    if (xwrite(1, m + 0x2000, 26) != 26) xexit(1);
    i64 at = xmmap(BIG_LEN, PROT_READ, MAP_PRIVATE, fd);
    if (at < 0 && at > -4096) xexit(2);
    if (xwrite(1, (char *)at + 0x2000, 26) != 26) xexit(3);
    put("\n");
}

static char *shared_map;
static volatile int bad;

static void reader(struct thread *t) {
    char *m = shared_map;
    for (u64 i = 0; i < BIG_LEN - OFFSET; i += PAGE)
        if (m[i] != pat(OFFSET + i)) bad = 1;
    u64 mine = (t->arg + 1) * PAGE + 9;
    m[mine] = (char)('0' + t->arg);
    if (m[mine] != (char)('0' + t->arg)) bad = 1;
}

static void threads_case(void) {
    i64 fd = open_big();
    shared_map = map_shifted(fd, PROT_READ | PROT_WRITE);
    for (int i = 0; i < 8; i++) {
        threads[i].arg = (u64)i;
        if (spawn(i, reader) <= 0) xexit(1);
    }
    for (int i = 0; i < 8; i++) join(i);
    if (bad) xexit(2);
    for (int i = 0; i < 8; i++)
        if (shared_map[(u64)(i + 1) * PAGE + 9] != (char)('0' + i)) xexit(3);
    if (shared_map[9 * PAGE + 9] != pat(OFFSET + 9 * PAGE + 9)) xexit(4);
    put("threads ok\n");
}

static void reuse(void) {
    u64 seen[3];
    for (int round = 0; round < 3; round++) {
        i64 pid = fork();
        if (pid < 0) xexit(1);
        if (pid == 0) {
            i64 fd = open_big();
            char *m = map_shifted(fd, PROT_READ | PROT_WRITE);
            if (!shows_file(m)) xexit(20);
            m[PAGE] = 'r';
            m[4UL << 20] = 'r';
            xexit(0);
        }
        if (reap(pid) != 0) xexit(2);
        seen[round] = free_ram();
    }
    if (seen[1] != seen[0] || seen[2] != seen[0]) xexit(3);
    put("reuse ok\n");
}

/* A mapping that needs more tables than are free, while some are, takes a new table
   block. The first block's 512 tables are all this program's: it maps no file but these. */
#define SMALL_MAPS 508UL
static void tables_case(void) {
    i64 fd = open_big();
    i64 reserve = xmmap(SMALL_MAPS * BLOCK, 0, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (reserve < 0 && reserve > -4096) xexit(1);
    for (u64 i = 0; i < SMALL_MAPS; i++) {
        i64 want = reserve + (i64)(i * BLOCK + SHIFT);
        i64 at = sc(SYS_mmap, want, (i64)PAGE, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd, 0);
        if (at != want) xexit(2);
    }
    if (((char *)reserve)[(SMALL_MAPS - 1) * BLOCK + SHIFT + 3] != pat(3)) xexit(3);
    u64 before = free_ram();
    char *m = map_shifted(fd, PROT_READ);
    if (!shows_file(m)) xexit(4);
    if (before - free_ram() > 2 * BLOCK) xexit(5);
    put("tables ok\n");
}

/* A second thread makes the sentry take its lock, so a zeroing may be kept for later. */
static volatile int copy_done;
static void copy_waiter(struct thread *t) {
    (void)t;
    while (!copy_done) futex(&copy_done, FUTEX_WAIT, 0);
}

static void copy_case(void) {
    if (spawn(0, copy_waiter) <= 0) xexit(1);
    /* Opened to write, in a world with a layer: a shared writable mapping is a copy whose
       writes reach the file. */
    i64 fd = xopen(AT_FDCWD, "/d/big.bin", O_RDWR);
    if (fd < 0) xexit(90);
    /* 4 MiB written, then a 1 MiB hole in its first block, so the hole's block stays backed. */
    i64 w = xmmap(4UL << 20, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (w < 0 && w > -4096) xexit(2);
    for (u64 i = 0; i < (4UL << 20); i += PAGE) ((char *)w)[i] = 'Q';
    i64 hole = (w + (i64)BLOCK - 1) / (i64)BLOCK * (i64)BLOCK + (i64)(256UL << 10);
    if (xmunmap((void *)hole, 1UL << 20) != 0) xexit(3);
    i64 at = sc(SYS_mmap, hole, 1L << 20, PROT_READ | PROT_WRITE, MAP_SHARED | MAP_FIXED, fd, 0);
    if (at != hole) xexit(4);
    for (u64 i = 0; i < (1UL << 20); i += 997)
        if (((char *)at)[i] != pat(i)) xexit(5);
    /* A write through the mapping is in the file after munmap. */
    ((char *)at)[7] = '#';
    if (xmunmap((void *)at, 1UL << 20) != 0) xexit(6);
    char b = 0;
    if (sc(SYS_pread64, fd, (i64)&b, 1, 7, 0, 0) != 1 || b != '#') xexit(7);
    copy_done = 1;
    futex(&copy_done, FUTEX_WAKE, 1);
    join(0);
    put("copy ok\n");
}

static void exec_case(void) {
    i64 fd = xopen(AT_FDCWD, "/d/code.bin", O_RDONLY);
    if (fd < 0) xexit(1);
    i64 reserve = xmmap(4UL << 20, 0, MAP_PRIVATE | MAP_ANONYMOUS, -1);
    if (reserve < 0 && reserve > -4096) xexit(2);
    i64 at = sc(SYS_mmap, reserve + (i64)SHIFT, (i64)CODE_LEN, PROT_READ | PROT_EXEC, MAP_PRIVATE | MAP_FIXED, fd, 0);
    if (at != reserve + (i64)SHIFT) xexit(3);
    int (*shifted)(void) = (int (*)(void))(at + (i64)CODE_AT);
    if (shifted() != 42) xexit(4);
    i64 own = xmmap(CODE_LEN, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd);
    if (own < 0 && own > -4096) xexit(5);
    int (*in_image)(void) = (int (*)(void))(own + (i64)CODE_AT);
    if (in_image() != 42) xexit(6);
    put("exec ok\n");
}

void c_main(i64 argc, char **argv) {
    if (argc < 2) xexit(100);
    const char *c = argv[1];
    if (same(c, "shift")) shift();
    else if (same(c, "write")) write_case();
    else if (same(c, "unmap")) unmap();
    else if (same(c, "fork")) fork_case();
    else if (same(c, "stdout")) stdout_case();
    else if (same(c, "threads")) threads_case();
    else if (same(c, "reuse")) reuse();
    else if (same(c, "exec")) exec_case();
    else if (same(c, "tables")) tables_case();
    else if (same(c, "copy")) copy_case();
    else xexit(101);
    xexit(0);
}
