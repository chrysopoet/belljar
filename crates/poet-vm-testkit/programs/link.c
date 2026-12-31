/* Sockets whose connections leave the world (ADR nz4h). The first argument names the case:
     socket FAMILY   makes a stream socket of FAMILY and prints {"result":N}
     echo PORT       connects to 127.0.0.1:PORT, writes "ping\n", reads the answer with a blocking
                     read and prints it
     unix PATH       the same over the Unix socket PATH
     poll PORT       the same with a non-blocking socket, waiting in ppoll before the read
     epoll PORT      the same, waiting in an edge-triggered epoll set, reading until EAGAIN
     edges PORT      the same as an async runtime waits: one edge-triggered entry for input and
                     output, reported writable first; then a read that finds nothing, then "go\n",
                     after which the server answers, and waits until an event with input comes
     short PORT      the same, twice on one connection, as a runtime's reactor and reader do:
                     the set is looked at again before the answer is read, the answer is read
                     once with no read until EAGAIN (it is shorter than asked), and the second
                     answer is there (FIONREAD) before the next wait; prints both answers
     refused PORT    connects and prints {"connect":N}
     peer PORT       connects and prints the port getpeername gives
     shut PORT       connects, shuts its writing side, then a write prints {"write":N}          */
#include "sys.h"

#define SYS_socket 198
#define SYS_connect 203
#define SYS_getpeername 205
#define SYS_shutdown 210
#define SYS_ppoll 73
#define SYS_epoll_create1 20
#define SYS_epoll_ctl 21
#define SYS_epoll_pwait 22
#define SYS_sendto 206
#define AF_UNIX 1
#define AF_INET 2
#define SOCK_STREAM 1
#define SOCK_NONBLOCK 04000
#define MSG_NOSIGNAL 0x4000
#define EAGAIN 11
#define SYS_nanosleep 101
#define SYS_ioctl 29
#define FIONREAD 0x541B

static void sleep_ms(i64 ms) {
    struct { i64 s; i64 ns; } t = { 0, ms * 1000000 };
    sc(SYS_nanosleep, (i64)&t, 0, 0, 0, 0, 0);
}

static i64 num(const char *p) {
    i64 v = 0;
    for (; *p >= '0' && *p <= '9'; p++) v = v * 10 + (*p - '0');
    return v;
}

static void put_signed(i64 v) {
    if (v < 0) { put("-"); put_u64((u64)(-v)); } else put_u64((u64)v);
}

static void field(const char *name, i64 v) {
    put("{\""); put(name); put("\":"); put_signed(v); put("}\n");
}

struct sockaddr_in { unsigned short family; unsigned short port; unsigned char addr[4]; unsigned char zero[8]; };
struct sockaddr_un { unsigned short family; char path[108]; };

static i64 inet_socket(i64 flags) { return sc(SYS_socket, AF_INET, SOCK_STREAM | flags, 0, 0, 0, 0); }

static i64 connect_port(i64 fd, i64 port) {
    struct sockaddr_in a = { AF_INET, (unsigned short)(((port & 0xff) << 8) | ((port >> 8) & 0xff)), {127, 0, 0, 1}, {0} };
    return sc(SYS_connect, fd, (i64)&a, sizeof a, 0, 0, 0);
}

static char buf[256];

/* Writes "ping\n" and prints the answer, read once. */
static void ping(i64 fd) {
    if (xwrite(fd, "ping\n", 5) != 5) xexit(3);
}

static void print_answer(i64 n) {
    if (n <= 0) { field("read", n); return; }
    put("answer:"); xwrite(1, buf, (u64)n);
}

void c_main(i64 argc, char **argv) {
    if (argc < 3) xexit(2);
    const char *what = argv[1];
    if (what[0] == 's' && what[1] == 'o') {
        field("result", sc(SYS_socket, num(argv[2]), SOCK_STREAM, 0, 0, 0, 0));
        return;
    }
    if (what[0] == 'u') {
        i64 fd = sc(SYS_socket, AF_UNIX, SOCK_STREAM, 0, 0, 0, 0);
        if (fd < 0) { field("socket", fd); return; }
        struct sockaddr_un a = { AF_UNIX, {0} };
        u64 n = slen(argv[2]);
        for (u64 i = 0; i < n && i < 107; i++) a.path[i] = argv[2][i];
        i64 c = sc(SYS_connect, fd, (i64)&a, 2 + n + 1, 0, 0, 0);
        if (c < 0) { field("connect", c); return; }
        ping(fd);
        print_answer(xread(fd, buf, sizeof buf));
        xclose(fd);
        return;
    }
    i64 port = num(argv[2]);
    int nonblock = what[0] == 'p' && what[1] == 'o';
    int epoll = what[0] == 'e' && what[1] == 'p';
    int edges = what[0] == 'e' && what[1] == 'd';
    int shortr = what[0] == 's' && what[1] == 'h' && what[2] == 'o';
    i64 fd = inet_socket(nonblock || epoll || edges || shortr ? SOCK_NONBLOCK : 0);
    if (fd < 0) { field("socket", fd); return; }
    i64 c = connect_port(fd, port);
    if (what[0] == 'r') { field("connect", c); return; }
    if (c < 0) { field("connect", c); return; }
    if (what[0] == 'p' && what[1] == 'e') {
        struct sockaddr_in peer;
        unsigned int len = sizeof peer;
        i64 r = sc(SYS_getpeername, fd, (i64)&peer, (i64)&len, 0, 0, 0);
        if (r < 0) { field("getpeername", r); return; }
        field("peer", ((peer.port & 0xff) << 8) | (peer.port >> 8));
        return;
    }
    if (shortr) {
        i64 ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
        struct { unsigned int events; u64 data; } ev = { 1u | 4u | 0x2000u | (1u << 31), 9 }, out[4];
        if (sc(SYS_epoll_ctl, ep, 1, fd, (i64)&ev, 0, 0) != 0) xexit(4);
        for (int round = 0; round < 2; round++) {
            ping(fd);
            /* The second answer is there before the wait looks: FIONREAD asks without reading. */
            if (round == 1) {
                int waiting = 0;
                for (int i = 0; i < 5000 && waiting == 0; i++) {
                    if (sc(SYS_ioctl, fd, FIONREAD, (i64)&waiting, 0, 0, 0) != 0) xexit(6);
                    if (waiting == 0) sleep_ms(1);
                }
                if (waiting == 0) { field("waiting", 0); return; }
            }
            int got_input = 0;
            for (int i = 0; i < 4 && !got_input; i++) {
                i64 n = sc(SYS_epoll_pwait, ep, (i64)out, 4, 5000, 0, 8);
                if (n != 1) { field("epoll", n); return; }
                got_input = out[0].events & 1;
            }
            if (!got_input) { field("input", round); return; }
            /* The reactor looks again before the reader reads: nothing new. */
            i64 again = sc(SYS_epoll_pwait, ep, (i64)out, 4, 0, 0, 8);
            if (again != 0) { field("again", again); return; }
            /* One read: the answer is shorter than the buffer, so it is all there is. */
            print_answer(xread(fd, buf, sizeof buf));
        }
        return;
    }
    if (what[0] == 's' && what[1] == 'h') {
        sc(SYS_shutdown, fd, 1, 0, 0, 0, 0);
        field("write", sc(SYS_sendto, fd, (i64)"x", 1, MSG_NOSIGNAL, 0, 0));
        return;
    }
    if (nonblock) {
        /* Nothing has been sent, so a read finds nothing yet. */
        field("early", xread(fd, buf, sizeof buf));
        ping(fd);
        struct { int fd; short events; short revents; } p = { (int)fd, 1, 0 };
        struct { i64 s; i64 ns; } limit = { 5, 0 };
        i64 r = sc(SYS_ppoll, (i64)&p, 1, (i64)&limit, 0, 8, 0);
        if (r != 1 || !(p.revents & 1)) { field("ppoll", r); return; }
        print_answer(xread(fd, buf, sizeof buf));
        return;
    }
    if (epoll) {
        i64 ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
        struct { unsigned int events; u64 data; } ev = { 1u | (1u << 31), 7 }, out[4];
        if (sc(SYS_epoll_ctl, ep, 1, fd, (i64)&ev, 0, 0) != 0) xexit(4);
        ping(fd);
        i64 n = sc(SYS_epoll_pwait, ep, (i64)out, 4, 5000, 0, 8);
        if (n != 1 || out[0].data != 7) { field("epoll", n); return; }
        i64 got = 0, r;
        while ((r = xread(fd, buf + got, sizeof buf - (u64)got)) > 0) got += r;
        if (r != -EAGAIN && r != 0) { field("drain", r); return; }
        print_answer(got);
        return;
    }
    if (edges) {
        i64 ep = sc(SYS_epoll_create1, 0, 0, 0, 0, 0, 0);
        /* EPOLLIN | EPOLLOUT | EPOLLRDHUP | EPOLLET, as tokio registers a socket. */
        struct { unsigned int events; u64 data; } ev = { 1u | 4u | 0x2000u | (1u << 31), 9 }, out[4];
        if (sc(SYS_epoll_ctl, ep, 1, fd, (i64)&ev, 0, 0) != 0) xexit(4);
        i64 n = sc(SYS_epoll_pwait, ep, (i64)out, 4, 5000, 0, 8);
        if (n != 1 || !(out[0].events & 4)) { field("writable", n); return; }
        ping(fd);
        /* The server answers only after "go", so this read finds nothing. */
        i64 r = xread(fd, buf, sizeof buf);
        if (r != -EAGAIN) { field("early", r); return; }
        if (xwrite(fd, "go\n", 3) != 3) xexit(5);
        /* Each wait ends with an event; the answer's input comes in one of the first few. */
        for (int i = 0; i < 4; i++) {
            n = sc(SYS_epoll_pwait, ep, (i64)out, 4, 5000, 0, 8);
            if (n != 1) { field("epoll", n); return; }
            if (out[0].events & 1) {
                i64 got = 0;
                while ((r = xread(fd, buf + got, sizeof buf - (u64)got)) > 0) got += r;
                print_answer(got);
                return;
            }
        }
        field("input", 0);
        return;
    }
    ping(fd);
    print_answer(xread(fd, buf, sizeof buf));
    xclose(fd);
}
