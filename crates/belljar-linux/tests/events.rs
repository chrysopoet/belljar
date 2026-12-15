//! Event counters, epoll sets, `capget`, io_uring refused, and a socket's options and shutdown,
//! decided against a fake program memory.

mod rig;

use belljar_linux::{EPOLL_SETS, EVENTFDS, Memory, Sentry, SliceMemory, Step, errno, nr};
use rig::{AT_FDCWD, O_CLOEXEC, O_RDONLY, Rig, ret};

const EFD_NONBLOCK: u64 = 0o4000;
const EFD_SEMAPHORE: u64 = 1;
const F_GETFD: u64 = 1;
const F_GETFL: u64 = 3;
const FIONREAD: u64 = 0x541B;
const ENFILE: i64 = 23;
const ENOTTY: i64 = 25;
const EPIPE: i64 = 32;
const ENOPROTOOPT: i64 = 92;
const ENOTSOCK: i64 = 88;
const EPOLL_CTL_ADD: u64 = 1;
const EPOLL_CTL_DEL: u64 = 2;
const EPOLL_CTL_MOD: u64 = 3;
const EPOLLIN: u32 = 0x1;
const EPOLLOUT: u32 = 0x4;
const EPOLLHUP: u32 = 0x10;
const EPOLLRDHUP: u32 = 0x2000;
const EPOLLEXCLUSIVE: u32 = 1 << 28;
const EPOLLONESHOT: u32 = 1 << 30;
const EPOLLET: u32 = 1 << 31;
const POLLIN: u16 = 0x1;
const AF_UNIX: u64 = 1;
const SOCK_STREAM: u64 = 1;
const MSG_NOSIGNAL: u64 = 0x4000;
const SOL_SOCKET: u64 = 1;
const SO_ERROR: u64 = 4;
const SO_SNDBUF: u64 = 7;
const SO_RCVBUF: u64 = 8;
const SO_TYPE: u64 = 3;
const CAP_V1: u32 = 0x1998_0330;
const CAP_V3: u32 = 0x2008_0522;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

fn word(s: &S<'_>, at: u64) -> u64 {
    u64::from_le_bytes(s.memory().bytes(at, 8).unwrap().try_into().unwrap())
}

fn put_word(s: &mut S<'_>, at: u64, v: u64) {
    s.memory_mut()
        .bytes_mut(at, 8)
        .unwrap()
        .copy_from_slice(&v.to_le_bytes());
}

fn eventfd(s: &mut S<'_>, init: u64, flags: u64) -> u64 {
    let fd = ret(s, nr::EVENTFD2, [init, flags, 0, 0, 0, 0]);
    assert!(fd >= 3, "eventfd2 gave {fd}");
    fd as u64
}

fn add(s: &mut S<'_>, fd: u64, buf: u64, v: u64) -> Step {
    put_word(s, buf, v);
    s.syscall(nr::WRITE, [fd, buf, 8, 0, 0, 0])
}

fn take(s: &mut S<'_>, fd: u64, buf: u64) -> Result<u64, Step> {
    match s.syscall(nr::READ, [fd, buf, 8, 0, 0, 0]) {
        Step::Return(8) => Ok(word(s, buf)),
        other => Err(other),
    }
}

fn epoll(s: &mut S<'_>) -> u64 {
    let fd = ret(s, nr::EPOLL_CREATE1, [0, 0, 0, 0, 0, 0]);
    assert!(fd >= 3, "epoll_create1 gave {fd}");
    fd as u64
}

/// `epoll_ctl` with the event `events` and `data`, written at `ev`.
fn ctl(s: &mut S<'_>, ep: u64, op: u64, fd: u64, ev: u64, events: u32, data: u64) -> i64 {
    let mut b = events.to_le_bytes().to_vec();
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&data.to_le_bytes());
    s.memory_mut()
        .bytes_mut(ev, 16)
        .unwrap()
        .copy_from_slice(&b);
    ret(s, nr::EPOLL_CTL, [ep, op, fd, ev, 0, 0])
}

/// `epoll_pwait` with up to `max` events at `out`; the (events, data) it reported, or the step.
fn wait(s: &mut S<'_>, ep: u64, out: u64, max: u64, ms: i64) -> Result<Vec<(u32, u64)>, Step> {
    match s.syscall(nr::EPOLL_PWAIT, [ep, out, max, ms as u64, 0, 8]) {
        Step::Return(n) if n >= 0 => Ok((0..n as u64)
            .map(|i| {
                let b = s.memory().bytes(out + i * 16, 16).unwrap();
                (
                    u32::from_le_bytes(b[..4].try_into().unwrap()),
                    u64::from_le_bytes(b[8..].try_into().unwrap()),
                )
            })
            .collect()),
        other => Err(other),
    }
}

fn two(s: &S<'_>, out: u64) -> (u64, u64) {
    let b = s.memory().bytes(out, 8).unwrap();
    (
        u64::from(u32::from_le_bytes(b[..4].try_into().unwrap())),
        u64::from(u32::from_le_bytes(b[4..].try_into().unwrap())),
    )
}

fn pipe(s: &mut S<'_>, out: u64) -> (u64, u64) {
    assert_eq!(ret(s, nr::PIPE2, [out, 0, 0, 0, 0, 0]), 0);
    two(s, out)
}

fn socketpair(s: &mut S<'_>, out: u64) -> (u64, u64) {
    assert_eq!(
        ret(s, nr::SOCKETPAIR, [AF_UNIX, SOCK_STREAM, 0, out, 0, 0]),
        0
    );
    two(s, out)
}

#[test]
fn a_counter_adds_on_write_and_gives_its_count_on_read() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let fd = eventfd(&mut s, 5, 0);
    assert_eq!(add(&mut s, fd, buf, 7), Step::Return(8));
    assert_eq!(take(&mut s, fd, buf), Ok(12), "the start and the write");
    // A semaphore gives 1 at a time.
    let sem = eventfd(&mut s, 2, EFD_SEMAPHORE | EFD_NONBLOCK);
    assert_eq!(take(&mut s, sem, buf), Ok(1));
    assert_eq!(take(&mut s, sem, buf), Ok(1));
    assert_eq!(take(&mut s, sem, buf), Err(Step::Return(-errno::EAGAIN)));
    // The limits: 8 bytes at least, and no write of all ones.
    assert_eq!(
        s.syscall(nr::READ, [fd, buf, 7, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(add(&mut s, fd, buf, u64::MAX), Step::Return(-errno::EINVAL));
    // A count at its largest refuses a write that would pass it.
    let full = eventfd(&mut s, 0, EFD_NONBLOCK);
    assert_eq!(add(&mut s, full, buf, u64::MAX - 1), Step::Return(8));
    assert_eq!(add(&mut s, full, buf, 1), Step::Return(-errno::EAGAIN));
    assert_eq!(add(&mut s, full, buf, 0), Step::Return(8), "0 always fits");
}

#[test]
fn a_counter_checks_its_flags_and_answers_as_a_file_with_no_name() {
    let mut rig = Rig::new();
    let stat = rig.put(&[0; 128]);
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::EVENTFD2, [0, 0o10, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    let fd = eventfd(&mut s, 0, EFD_NONBLOCK | O_CLOEXEC);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [fd, F_GETFL, 0, 0, 0, 0]),
        2 | 0o4000
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::FSTAT, [fd, stat, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(stat + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode, 0o600);
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 0, 0, 0, 0, 0]), -errno::ESPIPE);
    assert_eq!(
        ret(&mut s, nr::IOCTL, [fd, FIONREAD, stat, 0, 0, 0]),
        -ENOTTY
    );
    assert_eq!(
        ret(&mut s, nr::MMAP, [0, 4096, 1, 2, fd, 0]),
        -errno::ENODEV
    );
    // 32 counters, then none until one closes.
    let mut open = vec![fd];
    while open.len() < EVENTFDS {
        open.push(eventfd(&mut s, 0, 0));
    }
    assert_eq!(ret(&mut s, nr::EVENTFD2, [0, 0, 0, 0, 0, 0]), -ENFILE);
    assert_eq!(ret(&mut s, nr::CLOSE, [open[3], 0, 0, 0, 0, 0]), 0);
    eventfd(&mut s, 0, 0);
}

#[test]
fn a_blocking_read_of_an_empty_counter_waits_for_a_write() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let fd = eventfd(&mut s, 0, 0);
    let Err(Step::Block(w)) = take(&mut s, fd, buf) else {
        panic!("an empty counter waits");
    };
    assert_eq!(w.timeout_ns, None);
    s.on_thread(1);
    assert_eq!(add(&mut s, fd, buf, 4), Step::Return(8));
    let wake = s.wake_due().expect("the write wakes the reader");
    assert_eq!(wake.addr, w.addr);
    s.on_thread(0);
    assert_eq!(take(&mut s, fd, buf), Ok(4));
}

#[test]
fn epoll_ctl_follows_linux() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 8]);
    let path = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::EPOLL_CREATE1, [1, 0, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    let ep = epoll(&mut s);
    let (r, _) = pipe(&mut s, out);
    let file = ret(&mut s, nr::OPENAT, [AT_FDCWD, path, O_RDONLY, 0, 0, 0]) as u64;
    let other = epoll(&mut s);
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, 99, ev, EPOLLIN, 0),
        -errno::EBADF
    );
    assert_eq!(
        ctl(&mut s, r, EPOLL_CTL_ADD, r, ev, EPOLLIN, 0),
        -errno::EINVAL,
        "not a set"
    );
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, ep, ev, EPOLLIN, 0),
        -errno::EINVAL,
        "itself"
    );
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, other, ev, EPOLLIN, 0),
        -errno::EINVAL,
        "a set"
    );
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, file, ev, EPOLLIN, 0),
        -errno::EPERM,
        "a file"
    );
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, r, ev, 1 << 20, 0),
        -errno::EINVAL,
        "a bit"
    );
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_MOD, r, ev, EPOLLIN, 0),
        -errno::ENOENT
    );
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_DEL, r, ev, 0, 0), -errno::ENOENT);
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, r, ev, EPOLLIN, 1), 0);
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, r, ev, EPOLLIN, 1),
        -errno::EEXIST
    );
    assert_eq!(
        ctl(
            &mut s,
            ep,
            EPOLL_CTL_MOD,
            r,
            ev,
            EPOLLIN | EPOLLEXCLUSIVE,
            1
        ),
        -errno::EINVAL
    );
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_MOD, r, ev, EPOLLIN, 2), 0);
    assert_eq!(
        ret(&mut s, nr::EPOLL_CTL, [ep, EPOLL_CTL_DEL, r, 0, 0, 0]),
        0,
        "no event read"
    );
    assert_eq!(
        ctl(&mut s, ep, 9, r, ev, EPOLLIN, 0),
        -errno::EINVAL,
        "an operation"
    );
    // The streams are pipes the host reads: the output takes writes, the input is hung up.
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, 1, ev, EPOLLOUT, 11), 0);
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, 0, ev, EPOLLIN, 10), 0);
    assert_eq!(
        wait(&mut s, ep, ev, 8, 0),
        Ok(vec![(EPOLLOUT, 11), (EPOLLHUP, 10)])
    );
    assert_eq!(
        ret(&mut s, nr::READ, [ep, out, 8, 0, 0, 0]),
        -errno::EINVAL,
        "a set is not read"
    );
}

#[test]
fn a_level_triggered_entry_is_reported_while_ready_and_a_wait_blocks_until_a_change() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let byte = rig.put(b"x");
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let (r, w) = pipe(&mut s, out);
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, r, ev, EPOLLIN, 42), 0);
    assert_eq!(
        wait(&mut s, ep, out, 4, 0),
        Ok(vec![]),
        "a limit of 0 does not wait"
    );
    assert_eq!(
        s.syscall(nr::EPOLL_PWAIT, [ep, out, 0, 0, 0, 8]),
        Step::Return(-errno::EINVAL)
    );
    // No limit: a wait on the poll word, which a write from another thread moves.
    let Err(Step::Block(blocked)) = wait(&mut s, ep, out, 4, -1) else {
        panic!("nothing is ready: the wait blocks");
    };
    assert_eq!(blocked.timeout_ns, None);
    s.on_thread(1);
    assert_eq!(ret(&mut s, nr::WRITE, [w, byte, 1, 0, 0, 0]), 1);
    assert_eq!(s.wake_due().map(|w| w.addr), Some(blocked.addr));
    s.on_thread(0);
    assert_eq!(wait(&mut s, ep, out, 4, -1), Ok(vec![(EPOLLIN, 42)]));
    assert_eq!(
        wait(&mut s, ep, out, 4, -1),
        Ok(vec![(EPOLLIN, 42)]),
        "still ready"
    );
    // The writer's close hangs it up.
    let _ = ret(&mut s, nr::READ, [r, out, 1, 0, 0, 0]);
    assert_eq!(ret(&mut s, nr::CLOSE, [w, 0, 0, 0, 0, 0]), 0);
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLHUP, 42)]));
}

#[test]
fn a_wait_with_a_limit_gives_up_at_its_time() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let fd = eventfd(&mut s, 0, EFD_NONBLOCK);
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN, 1), 0);
    s.at(0);
    let Err(Step::Block(w)) = wait(&mut s, ep, out, 4, 30) else {
        panic!("the wait blocks");
    };
    assert_eq!(w.timeout_ns, Some(30_000_000));
    // Woken by something else at 10 ms: it waits for what is left.
    s.at(240_000);
    let Err(Step::Block(w)) = wait(&mut s, ep, out, 4, 30) else {
        panic!("the wait goes on");
    };
    assert_eq!(w.timeout_ns, Some(20_000_000));
    s.at(720_000);
    assert_eq!(
        wait(&mut s, ep, out, 4, 30),
        Ok(vec![]),
        "its time has come"
    );
}

#[test]
fn an_edge_triggered_entry_reports_each_change_once() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let fd = eventfd(&mut s, 0, EFD_NONBLOCK);
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN | EPOLLET, 7),
        0
    );
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![]));
    assert_eq!(add(&mut s, fd, buf, 1), Step::Return(8));
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLIN, 7)]));
    assert_eq!(
        wait(&mut s, ep, out, 4, 0),
        Ok(vec![]),
        "readable, but no new edge"
    );
    assert_eq!(add(&mut s, fd, buf, 1), Step::Return(8));
    assert_eq!(
        wait(&mut s, ep, out, 4, 0),
        Ok(vec![(EPOLLIN, 7)]),
        "a new write is an edge"
    );
    // EPOLL_CTL_MOD arms it again.
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_MOD, fd, ev, EPOLLIN | EPOLLET, 8),
        0
    );
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLIN, 8)]));
}

#[test]
fn a_one_shot_entry_reports_once_until_it_is_changed() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let fd = eventfd(&mut s, 1, EFD_NONBLOCK);
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN | EPOLLONESHOT, 3),
        0
    );
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLIN, 3)]));
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![]));
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_MOD, fd, ev, EPOLLIN | EPOLLONESHOT, 4),
        0
    );
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLIN, 4)]));
}

#[test]
fn a_wait_reports_at_most_max_events() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    for data in 0..3 {
        let fd = eventfd(&mut s, 1, EFD_NONBLOCK);
        assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN, data), 0);
    }
    assert_eq!(wait(&mut s, ep, out, 2, 0).map(|v| v.len()), Ok(2));
    assert_eq!(wait(&mut s, ep, out, 8, 0).map(|v| v.len()), Ok(3));
}

#[test]
fn a_closed_description_leaves_every_set_and_a_closed_set_is_free_again() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let fd = eventfd(&mut s, 1, EFD_NONBLOCK);
    let dup = ret(&mut s, nr::DUP, [fd, 0, 0, 0, 0, 0]) as u64;
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN, 5), 0);
    // A duplicate keeps the description open, so the entry stays, as on Linux.
    assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![(EPOLLIN, 5)]));
    // Its last name goes: so does the entry, and a new counter under the same number is not it.
    assert_eq!(ret(&mut s, nr::CLOSE, [dup, 0, 0, 0, 0, 0]), 0);
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![]));
    let again = eventfd(&mut s, 1, EFD_NONBLOCK);
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![]));
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, again, ev, EPOLLIN, 6), 0);
    // 32 sets, then none until one closes; a closed set's entries go with it.
    let mut sets = vec![ep];
    while sets.len() < EPOLL_SETS {
        sets.push(epoll(&mut s));
    }
    assert_eq!(ret(&mut s, nr::EPOLL_CREATE1, [0, 0, 0, 0, 0, 0]), -ENFILE);
    assert_eq!(ret(&mut s, nr::CLOSE, [ep, 0, 0, 0, 0, 0]), 0);
    let fresh = epoll(&mut s);
    assert_eq!(wait(&mut s, fresh, out, 4, 0), Ok(vec![]), "an empty set");
}

#[test]
fn ppoll_reports_a_counter_and_a_set() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let fds = rig.put(&[0; 16]);
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let fd = eventfd(&mut s, 0, EFD_NONBLOCK);
    assert_eq!(ctl(&mut s, ep, EPOLL_CTL_ADD, fd, ev, EPOLLIN, 0), 0);
    let mut entries = Vec::new();
    for f in [fd, ep] {
        entries.extend_from_slice(&(f as i32).to_le_bytes());
        entries.extend_from_slice(&POLLIN.to_le_bytes());
        entries.extend_from_slice(&0u16.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(fds, 16)
        .unwrap()
        .copy_from_slice(&entries);
    let zero = rig_zero(&mut s, buf);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 2, zero, 0, 8, 0]), 0);
    assert_eq!(add(&mut s, fd, buf, 1), Step::Return(8));
    assert_eq!(
        ret(&mut s, nr::PPOLL, [fds, 2, zero, 0, 8, 0]),
        2,
        "both readable"
    );
}

/// A `struct timespec` of zero at `at`, which takes 16 bytes from `at`.
fn rig_zero(s: &mut S<'_>, at: u64) -> u64 {
    s.memory_mut().bytes_mut(at, 8).unwrap().fill(0);
    at
}

#[test]
fn an_entry_of_a_socket_reports_the_peers_close_as_asked() {
    let mut rig = Rig::new();
    let ev = rig.put(&[0; 16]);
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    let ep = epoll(&mut s);
    let (a, b) = socketpair(&mut s, out);
    assert_eq!(
        ctl(&mut s, ep, EPOLL_CTL_ADD, a, ev, EPOLLIN | EPOLLRDHUP, 1),
        0
    );
    assert_eq!(wait(&mut s, ep, out, 4, 0), Ok(vec![]));
    assert_eq!(ret(&mut s, nr::CLOSE, [b, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        wait(&mut s, ep, out, 4, 0),
        Ok(vec![(EPOLLIN | EPOLLHUP | EPOLLRDHUP, 1)])
    );
}

/// A world's process holds no capability, so a mount and an unmount are `EPERM`, as Linux gives a
/// process without `CAP_SYS_ADMIN`, whatever they name.
#[test]
fn a_mount_and_an_unmount_are_refused_as_without_the_capability() {
    let mut rig = Rig::new();
    let source = rig.put(b"proc\0");
    let target = rig.put(b"/tmp/root/proc\0");
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::MOUNT, [source, target, source, 0, 0, 0]),
        -errno::EPERM
    );
    assert_eq!(ret(&mut s, nr::MOUNT, [0, 0, 0, 0, 0, 0]), -errno::EPERM);
    assert_eq!(
        ret(&mut s, nr::UMOUNT2, [target, 2, 0, 0, 0, 0]),
        -errno::EPERM
    );
}

#[test]
fn capget_reports_no_capability() {
    let mut rig = Rig::new();
    let header = rig.put(&[0; 8]);
    let data = rig.put(&[0xff; 24]);
    let mut s = rig.sentry();
    let set_header = |s: &mut S<'_>, version: u32, pid: i32| {
        let mut b = version.to_le_bytes().to_vec();
        b.extend_from_slice(&pid.to_le_bytes());
        s.memory_mut()
            .bytes_mut(header, 8)
            .unwrap()
            .copy_from_slice(&b);
    };
    set_header(&mut s, CAP_V3, 0);
    assert_eq!(ret(&mut s, nr::CAPGET, [header, data, 0, 0, 0, 0]), 0);
    assert_eq!(s.memory().bytes(data, 24).unwrap(), &[0; 24]);
    set_header(&mut s, CAP_V1, 1);
    assert_eq!(ret(&mut s, nr::CAPGET, [header, data, 0, 0, 0, 0]), 0);
    // An unknown version: the one this world knows is written back.
    set_header(&mut s, 7, 0);
    assert_eq!(
        ret(&mut s, nr::CAPGET, [header, data, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    let version = u32::from_le_bytes(s.memory().bytes(header, 4).unwrap().try_into().unwrap());
    assert_eq!(version, CAP_V3);
    set_header(&mut s, 7, 0);
    assert_eq!(
        ret(&mut s, nr::CAPGET, [header, 0, 0, 0, 0, 0]),
        0,
        "no data asked"
    );
    set_header(&mut s, CAP_V3, -1);
    assert_eq!(
        ret(&mut s, nr::CAPGET, [header, data, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    set_header(&mut s, CAP_V3, 99);
    assert_eq!(
        ret(&mut s, nr::CAPGET, [header, data, 0, 0, 0, 0]),
        -errno::ESRCH
    );
}

#[test]
fn io_uring_is_not_there_so_a_program_falls_back() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for call in [
        nr::IO_URING_SETUP,
        nr::IO_URING_ENTER,
        nr::IO_URING_REGISTER,
    ] {
        assert_eq!(ret(&mut s, call, [256, 0, 0, 0, 0, 0]), -errno::ENOSYS);
    }
}

#[test]
fn getsockopt_gives_a_pairs_buffers_and_no_error() {
    let mut rig = Rig::new();
    let out = rig.put(&[0; 8]);
    let value = rig.put(&[0; 8]);
    let len = rig.put(&[0; 4]);
    let mut s = rig.sentry();
    let (a, _) = socketpair(&mut s, out);
    let (r, _) = pipe(&mut s, out);
    let get = |s: &mut S<'_>, fd: u64, level: u64, name: u64| {
        s.memory_mut()
            .bytes_mut(len, 4)
            .unwrap()
            .copy_from_slice(&4u32.to_le_bytes());
        let answer = ret(s, nr::GETSOCKOPT, [fd, level, name, value, len, 0]);
        let v = i32::from_le_bytes(s.memory().bytes(value, 4).unwrap().try_into().unwrap());
        (answer, v)
    };
    assert_eq!(get(&mut s, a, SOL_SOCKET, SO_RCVBUF), (0, 65536));
    assert_eq!(get(&mut s, a, SOL_SOCKET, SO_SNDBUF), (0, 65536));
    assert_eq!(get(&mut s, a, SOL_SOCKET, SO_ERROR), (0, 0));
    assert_eq!(get(&mut s, a, SOL_SOCKET, SO_TYPE).0, -ENOPROTOOPT);
    assert_eq!(
        get(&mut s, a, 6, SO_RCVBUF).0,
        -ENOPROTOOPT,
        "another level"
    );
    assert_eq!(get(&mut s, r, SOL_SOCKET, SO_RCVBUF).0, -ENOTSOCK);
    assert_eq!(get(&mut s, 99, SOL_SOCKET, SO_RCVBUF).0, -errno::EBADF);
}

#[test]
fn shutdown_ends_a_side_of_a_pair_and_its_close_frees_the_rest() {
    let mut rig = Rig::new();
    let out = rig.put(&[0; 8]);
    let byte = rig.put(b"x");
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let (a, b) = socketpair(&mut s, out);
    assert_eq!(
        ret(&mut s, nr::SHUTDOWN, [a, 3, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    // a stops writing: b reads what was sent, then its end; a's write breaks.
    assert_eq!(ret(&mut s, nr::WRITE, [a, byte, 1, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::SHUTDOWN, [a, 1, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::SHUTDOWN, [a, 1, 0, 0, 0, 0]),
        0,
        "twice changes nothing"
    );
    assert_eq!(ret(&mut s, nr::READ, [b, buf, 8, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::READ, [b, buf, 8, 0, 0, 0]), 0, "the end");
    assert_eq!(
        ret(&mut s, nr::SENDTO, [a, byte, 1, MSG_NOSIGNAL, 0, 0]),
        -EPIPE
    );
    // a stops reading: its read is the end, and b's write breaks.
    assert_eq!(ret(&mut s, nr::SHUTDOWN, [a, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::READ, [a, buf, 8, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::SENDTO, [b, byte, 1, MSG_NOSIGNAL, 0, 0]),
        -EPIPE
    );
    assert_eq!(
        ret(&mut s, nr::SHUTDOWN, [byte, 0, 0, 0, 0, 0]),
        -errno::EBADF
    );
    // Both close: every pipe is free again, so every pair fits.
    for fd in [a, b] {
        assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
    }
    for _ in 0..belljar_linux::PIPES / 2 {
        socketpair(&mut s, out);
    }
}

#[test]
fn shutdown_of_what_is_not_a_socket_is_enotsock() {
    let mut rig = Rig::new();
    let out = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let (r, _) = pipe(&mut s, out);
    assert_eq!(ret(&mut s, nr::SHUTDOWN, [r, 1, 0, 0, 0, 0]), -ENOTSOCK);
    assert_eq!(
        ret(&mut s, nr::SHUTDOWN, [99, 1, 0, 0, 0, 0]),
        -errno::EBADF
    );
}
