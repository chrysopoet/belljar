//! Locks between the processes of a world (ADR 0066): `flock`, `fcntl`'s record locks and its
//! open-file-description locks, with Linux's rules for who holds what, what waits, and what
//! lets a lock go.

mod rig;

use belljar_linux::{LOCKS, Memory, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const FORK: u64 = 17;
const O_RDWR: u64 = 2;
const LOCK_SH: u64 = 1;
const LOCK_EX: u64 = 2;
const LOCK_NB: u64 = 4;
const LOCK_UN: u64 = 8;
const F_GETLK: u64 = 5;
const F_SETLK: u64 = 6;
const F_SETLKW: u64 = 7;
const F_OFD_GETLK: u64 = 36;
const F_OFD_SETLK: u64 = 37;
const F_OFD_SETLKW: u64 = 38;
const RD: i16 = 0;
const WR: i16 = 1;
const UN: i16 = 2;
const SEEK_CUR: i16 = 1;
const SEEK_END: i16 = 2;
const EDEADLK: i64 = 35;
const ENOLCK: i64 = 37;
const EOVERFLOW: i64 = 75;
const SIGUSR1: u64 = 10;
const SA_RESTART: u64 = 0x1000_0000;
const HANDLER: u64 = PROGRAM_BASE + 0x100;
const RESTORER: u64 = PROGRAM_BASE + 0x200;

/// `fork` from the thread in `slot`: the child's slot and PID.
fn fork(s: &mut S<'_>, slot: u32) -> (u32, i64) {
    s.on_thread(slot);
    match s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]) {
        Step::Start(t) => (t.slot, t.tid),
        other => panic!("fork gave {other:?}"),
    }
}

fn call(s: &mut S<'_>, slot: u32, nr: u64, args: [u64; 6]) -> i64 {
    s.on_thread(slot);
    ret(s, nr, args)
}

fn step(s: &mut S<'_>, slot: u32, nr: u64, args: [u64; 6]) -> Step {
    s.on_thread(slot);
    s.syscall(nr, args)
}

/// Opens `path` with `flags` from the thread in `slot`.
fn open(s: &mut S<'_>, slot: u32, path: u64, flags: u64) -> u64 {
    let fd = call(s, slot, nr::OPENAT, [AT_FDCWD, path, flags, 0o644, 0, 0]);
    assert!(fd >= 0, "opened: {fd}");
    fd as u64
}

fn flock(s: &mut S<'_>, slot: u32, fd: u64, op: u64) -> Step {
    step(s, slot, nr::FLOCK, [fd, op, 0, 0, 0, 0])
}

/// Writes a `struct flock` at `at`.
fn put_flock(s: &mut S<'_>, at: u64, l_type: i16, whence: i16, start: i64, len: i64, pid: i32) {
    let mut b = [0u8; 32];
    b[0..2].copy_from_slice(&l_type.to_le_bytes());
    b[2..4].copy_from_slice(&whence.to_le_bytes());
    b[8..16].copy_from_slice(&start.to_le_bytes());
    b[16..24].copy_from_slice(&len.to_le_bytes());
    b[24..28].copy_from_slice(&pid.to_le_bytes());
    s.memory_mut()
        .bytes_mut(at, 32)
        .unwrap()
        .copy_from_slice(&b);
}

/// Reads back the `struct flock` at `at`: type, whence, start, length, PID.
fn get_flock(s: &S<'_>, at: u64) -> (i16, i16, i64, i64, i32) {
    let b = s.memory().bytes(at, 32).unwrap();
    (
        i16::from_le_bytes([b[0], b[1]]),
        i16::from_le_bytes([b[2], b[3]]),
        i64::from_le_bytes(b[8..16].try_into().unwrap()),
        i64::from_le_bytes(b[16..24].try_into().unwrap()),
        i32::from_le_bytes(b[24..28].try_into().unwrap()),
    )
}

/// A record lock command from the thread in `slot`: the command, `l_type`, and `l_start` and
/// `l_len` from the file's start.
fn lock(s: &mut S<'_>, slot: u32, at: u64, fd: u64, request: (u64, i16, i64, i64)) -> Step {
    let (cmd, l_type, start, len) = request;
    put_flock(s, at, l_type, 0, start, len, 0);
    step(s, slot, nr::FCNTL, [fd, cmd, at, 0, 0, 0])
}

fn handle(s: &mut S<'_>, at: u64, flags: u64) {
    let mut act = Vec::new();
    for w in [HANDLER, flags, RESTORER, 0] {
        act.extend(w.to_le_bytes());
    }
    s.memory_mut()
        .bytes_mut(at, 32)
        .unwrap()
        .copy_from_slice(&act);
    assert_eq!(ret(s, nr::RT_SIGACTION, [SIGUSR1, at, 0, 8, 0, 0]), 0);
}

fn regs() -> belljar_linux::Regs {
    belljar_linux::Regs {
        sp: STACK.1 - 0x1000,
        pc: PROGRAM_BASE + 0x44,
        ..Default::default()
    }
}

#[test]
fn flock_keeps_two_processes_apart_and_a_waiter_takes_the_lock_once_it_is_let_go() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDONLY);
    assert_eq!(flock(&mut s, 0, a, LOCK_EX), Step::Return(0));
    let (child, _) = fork(&mut s, 0);
    // The child's own description of the file.
    let b = open(&mut s, child, path, O_RDONLY);
    assert_eq!(
        flock(&mut s, child, b, LOCK_EX | LOCK_NB),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        flock(&mut s, child, b, LOCK_SH | LOCK_NB),
        Step::Return(-errno::EAGAIN)
    );
    let Step::Block(w) = flock(&mut s, child, b, LOCK_EX) else {
        panic!("a lock held by another description waits");
    };
    assert!(s.wake_due().is_none(), "nothing went yet");
    assert_eq!(flock(&mut s, 0, a, LOCK_UN), Step::Return(0));
    let wake = s.wake_due().expect("the waiter is woken");
    assert_eq!(wake.addr, w.addr, "on the lock word");
    assert!(s.wake_due().is_none());
    assert_eq!(
        flock(&mut s, child, b, LOCK_EX),
        Step::Return(0),
        "asked again, it takes it"
    );
    assert_eq!(
        flock(&mut s, 0, a, LOCK_SH | LOCK_NB),
        Step::Return(-errno::EAGAIN)
    );
    // A lock asked for again by its owner is kept; the child's close lets it go.
    assert_eq!(flock(&mut s, child, b, LOCK_EX | LOCK_NB), Step::Return(0));
    assert_eq!(call(&mut s, child, nr::CLOSE, [b, 0, 0, 0, 0, 0]), 0);
    assert_eq!(flock(&mut s, 0, a, LOCK_EX | LOCK_NB), Step::Return(0));
}

#[test]
fn a_flock_lock_is_the_descriptions_so_a_forked_child_shares_it_until_the_last_close() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDONLY);
    let other = open(&mut s, 0, path, O_RDONLY);
    assert_eq!(flock(&mut s, 0, a, LOCK_EX), Step::Return(0));
    // A second description in the same process is another owner.
    assert_eq!(
        flock(&mut s, 0, other, LOCK_SH | LOCK_NB),
        Step::Return(-errno::EAGAIN)
    );
    let (child, _) = fork(&mut s, 0);
    // The child's descriptor names the same description: the lock is its own too.
    assert_eq!(flock(&mut s, child, a, LOCK_EX | LOCK_NB), Step::Return(0));
    assert_eq!(call(&mut s, 0, nr::CLOSE, [a, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        flock(&mut s, 0, other, LOCK_SH | LOCK_NB),
        Step::Return(-errno::EAGAIN),
        "the child's descriptor still names it"
    );
    assert_eq!(call(&mut s, child, nr::CLOSE, [a, 0, 0, 0, 0, 0]), 0);
    assert_eq!(flock(&mut s, 0, other, LOCK_SH | LOCK_NB), Step::Return(0));
}

#[test]
fn a_flock_conversion_lets_go_first_so_a_refused_one_leaves_the_file_unlocked() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDONLY);
    let b = open(&mut s, 0, path, O_RDONLY);
    assert_eq!(flock(&mut s, 0, a, LOCK_SH), Step::Return(0));
    assert_eq!(flock(&mut s, 0, b, LOCK_SH), Step::Return(0));
    assert_eq!(
        flock(&mut s, 0, a, LOCK_EX | LOCK_NB),
        Step::Return(-errno::EAGAIN)
    );
    // `a`'s shared lock went with the refused conversion: `b` converts.
    assert_eq!(flock(&mut s, 0, b, LOCK_EX | LOCK_NB), Step::Return(0));
    assert_eq!(flock(&mut s, 0, b, LOCK_SH), Step::Return(0), "a downgrade");
    assert_eq!(flock(&mut s, 0, a, LOCK_SH | LOCK_NB), Step::Return(0));
}

#[test]
fn flock_refuses_what_linux_refuses() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDONLY);
    assert_eq!(flock(&mut s, 0, a, 0), Step::Return(-errno::EINVAL));
    assert_eq!(
        flock(&mut s, 0, a, LOCK_SH | LOCK_EX),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(flock(&mut s, 0, 77, LOCK_SH), Step::Return(-errno::EBADF));
    assert_eq!(flock(&mut s, 0, a, LOCK_UN | LOCK_NB), Step::Return(0));
    // A pipe and a standard stream are files to lock too.
    assert_eq!(flock(&mut s, 0, 1, LOCK_EX), Step::Return(0));
}

#[test]
fn record_locks_cover_byte_ranges_and_f_getlk_names_the_holder() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 0, 10)),
        Step::Return(0)
    );
    let (child, _) = fork(&mut s, 0);
    // A record lock is not inherited: the child is another owner.
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 5, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, RD, 0, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 10, 10)),
        Step::Return(0),
        "past it"
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_GETLK, RD, 5, 1)),
        Step::Return(0)
    );
    assert_eq!(get_flock(&s, at), (WR, 0, 0, 10, 1), "PID 1's bytes 0 to 9");
    // The parent sees the child's lock, and none in its own.
    assert_eq!(lock(&mut s, 0, at, a, (F_GETLK, WR, 0, 0)), Step::Return(0));
    assert_eq!(get_flock(&s, at).0, WR);
    assert_eq!(get_flock(&s, at).2, 10);
    assert_eq!(
        lock(&mut s, 0, at, a, (F_GETLK, WR, 0, 10)),
        Step::Return(0)
    );
    assert_eq!(get_flock(&s, at).0, UN, "its own lock does not conflict");
    // Unlocking the middle splits the parent's lock in two.
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, UN, 3, 4)), Step::Return(0));
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 3, 4)),
        Step::Return(0)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 2, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 7, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_GETLK, WR, 7, 100)),
        Step::Return(0)
    );
    assert_eq!(get_flock(&s, at), (WR, 0, 7, 3, 1));
}

#[test]
fn locks_of_one_owner_join_and_a_downgrade_lets_readers_in() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 0, 5)), Step::Return(0));
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 5, 5)), Step::Return(0));
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 8, 12)),
        Step::Return(0)
    );
    let (child, _) = fork(&mut s, 0);
    assert_eq!(
        lock(&mut s, child, at, a, (F_GETLK, RD, 0, 1)),
        Step::Return(0)
    );
    assert_eq!(
        get_flock(&s, at),
        (WR, 0, 0, 20, 1),
        "one lock of bytes 0 to 19"
    );
    // The parent makes bytes 5 to 9 a read lock: the child may read them, and not write.
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, RD, 5, 5)), Step::Return(0));
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, RD, 5, 5)),
        Step::Return(0)
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, RD, 4, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 5, 1)),
        Step::Return(-errno::EAGAIN)
    );
}

#[test]
fn a_record_lock_goes_when_its_process_closes_any_descriptor_of_the_file_or_ends() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    let (child, _) = fork(&mut s, 0);
    let c = open(&mut s, child, path, O_RDWR);
    let again = open(&mut s, child, path, O_RDONLY);
    assert_eq!(
        lock(&mut s, child, at, c, (F_SETLK, WR, 0, 0)),
        Step::Return(0)
    );
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, RD, 0, 1)),
        Step::Return(-errno::EAGAIN)
    );
    // Another descriptor of the file, closed: the lock goes, as on Linux.
    assert_eq!(call(&mut s, child, nr::CLOSE, [again, 0, 0, 0, 0, 0]), 0);
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, RD, 0, 1)), Step::Return(0));
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, UN, 0, 0)), Step::Return(0));
    // Locked again, then the child ends.
    assert_eq!(
        lock(&mut s, child, at, c, (F_SETLK, WR, 0, 0)),
        Step::Return(0)
    );
    let Step::Block(w) = lock(&mut s, 0, at, a, (F_SETLKW, WR, 0, 1)) else {
        panic!("F_SETLKW waits");
    };
    s.on_thread(child);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    let mut woken = false;
    while let Some(wake) = s.wake_due() {
        woken |= wake.addr == w.addr;
    }
    assert!(woken, "the waiter is woken");
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLKW, WR, 0, 1)),
        Step::Return(0)
    );
}

#[test]
fn a_dup2_over_a_descriptor_of_the_file_lets_the_record_lock_go() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    let b = open(&mut s, 0, path, O_RDONLY);
    let (child, _) = fork(&mut s, 0);
    let c = open(&mut s, child, path, O_RDWR);
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 0, 0)), Step::Return(0));
    assert_eq!(
        lock(&mut s, child, at, c, (F_SETLK, WR, 0, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(call(&mut s, 0, nr::DUP3, [1, b, 0, 0, 0, 0]), b as i64);
    assert_eq!(
        lock(&mut s, child, at, c, (F_SETLK, WR, 0, 1)),
        Step::Return(0)
    );
}

#[test]
fn a_record_lock_that_would_close_a_cycle_is_edeadlk() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    let (child, _) = fork(&mut s, 0);
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 0, 1)), Step::Return(0));
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 1, 1)),
        Step::Return(0)
    );
    let Step::Block(_) = lock(&mut s, child, at, a, (F_SETLKW, WR, 0, 1)) else {
        panic!("the child waits for the parent's byte");
    };
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLKW, WR, 1, 1)),
        Step::Return(-EDEADLK),
        "the parent would wait for its own waiter"
    );
    // Without the wait, F_SETLK is EAGAIN as ever.
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 1, 1)),
        Step::Return(-errno::EAGAIN)
    );
    // Once the child is woken it waits for no one, until it asks again.
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, UN, 5, 1)), Step::Return(0));
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 5, 1)), Step::Return(0));
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, UN, 5, 1)), Step::Return(0));
    assert!(s.wake_due().is_some(), "the child is woken");
    let Step::Block(_) = lock(&mut s, 0, at, a, (F_SETLKW, WR, 1, 1)) else {
        panic!("the child's old wait no longer counts until it asks again");
    };
}

#[test]
fn a_thread_that_waits_for_something_else_waits_for_no_lock() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let fds = rig.put(&[0; 8]);
    let buf = rig.put(&[0; 8]);
    let act = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    assert_eq!(call(&mut s, 0, nr::PIPE2, [fds, 0, 0, 0, 0, 0]), 0);
    let read_end = u64::from(s.memory().bytes(fds, 1).unwrap()[0]);
    let (child, child_pid) = fork(&mut s, 0);
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 0, 1)), Step::Return(0));
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLK, WR, 1, 1)),
        Step::Return(0)
    );
    let Step::Block(_) = lock(&mut s, child, at, a, (F_SETLKW, WR, 0, 1)) else {
        panic!("the child waits for the parent's byte");
    };
    // Cut short by a signal, the child then waits on a pipe: its lock wait is over.
    s.on_thread(child);
    handle(&mut s, act, SA_RESTART);
    assert_eq!(
        call(&mut s, 0, nr::KILL, [child_pid as u64, SIGUSR1, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        lock(&mut s, child, at, a, (F_SETLKW, WR, 0, 1)),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    assert_eq!(
        s.deliver(&mut r, nr::FCNTL, a),
        belljar_linux::Delivery::Handled
    );
    let Step::Block(_) = step(&mut s, child, nr::READ, [read_end, buf, 1, 0, 0, 0]) else {
        panic!("an empty pipe's read waits");
    };
    let Step::Block(_) = lock(&mut s, 0, at, a, (F_SETLKW, WR, 1, 1)) else {
        panic!("no cycle: the child waits for the pipe");
    };
}

#[test]
fn open_file_description_locks_belong_to_the_description_and_meet_record_locks() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    let b = open(&mut s, 0, path, O_RDWR);
    assert_eq!(
        lock(&mut s, 0, at, a, (F_OFD_SETLK, WR, 0, 4)),
        Step::Return(0)
    );
    // Another description of the same process is another owner.
    assert_eq!(
        lock(&mut s, 0, at, b, (F_OFD_SETLK, RD, 0, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, 0, at, b, (F_SETLK, RD, 0, 1)),
        Step::Return(-errno::EAGAIN)
    );
    assert_eq!(
        lock(&mut s, 0, at, b, (F_OFD_GETLK, RD, 0, 1)),
        Step::Return(0)
    );
    assert_eq!(
        get_flock(&s, at),
        (WR, 0, 0, 4, -1),
        "an OFD lock's PID is -1"
    );
    let Step::Block(w) = lock(&mut s, 0, at, b, (F_OFD_SETLKW, WR, 2, 1)) else {
        panic!("F_OFD_SETLKW waits");
    };
    // The description's last close lets it go.
    assert_eq!(call(&mut s, 0, nr::CLOSE, [a, 0, 0, 0, 0, 0]), 0);
    assert_eq!(s.wake_due().map(|x| x.addr), Some(w.addr));
    assert_eq!(
        lock(&mut s, 0, at, b, (F_OFD_SETLKW, WR, 2, 1)),
        Step::Return(0)
    );
    // An OFD command needs l_pid 0.
    put_flock(&mut s, at, RD, 0, 0, 1, 7);
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [b, F_OFD_SETLK, at, 0, 0, 0]),
        Step::Return(-errno::EINVAL)
    );
}

#[test]
fn record_lock_commands_refuse_what_linux_refuses() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let ro = open(&mut s, 0, path, O_RDONLY);
    let rw = open(&mut s, 0, path, O_RDWR);
    assert_eq!(
        lock(&mut s, 0, at, ro, (F_SETLK, WR, 0, 1)),
        Step::Return(-errno::EBADF)
    );
    assert_eq!(
        lock(&mut s, 0, at, 1, (F_SETLK, RD, 0, 1)),
        Step::Return(-errno::EBADF)
    );
    assert_eq!(
        lock(&mut s, 0, at, ro, (F_SETLK, RD, 0, 1)),
        Step::Return(0)
    );
    assert_eq!(
        lock(&mut s, 0, at, rw, (F_SETLK, 3, 0, 1)),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        lock(&mut s, 0, at, rw, (F_GETLK, UN, 0, 1)),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        lock(&mut s, 0, at, rw, (F_SETLK, WR, -1, 1)),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        lock(&mut s, 0, at, rw, (F_SETLK, WR, 0, -1)),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(
        lock(&mut s, 0, at, rw, (F_SETLK, WR, i64::MAX, 2)),
        Step::Return(-EOVERFLOW)
    );
    put_flock(&mut s, at, WR, 3, 0, 1, 0);
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [rw, F_SETLK, at, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "a whence that is none"
    );
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [rw, F_SETLK, 0x10, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [99, F_SETLK, at, 0, 0, 0]),
        Step::Return(-errno::EBADF)
    );
}

#[test]
fn a_range_counts_from_the_offset_or_the_end_of_the_file() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let buf = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    assert_eq!(call(&mut s, 0, nr::READ, [a, buf, 2, 0, 0, 0]), 2);
    put_flock(&mut s, at, WR, SEEK_CUR, 1, 1, 0);
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [a, F_SETLK, at, 0, 0, 0]),
        Step::Return(0)
    );
    // "hello\n" is 6 bytes: from the end, -1 is its last.
    put_flock(&mut s, at, WR, SEEK_END, -1, 1, 0);
    assert_eq!(
        step(&mut s, 0, nr::FCNTL, [a, F_SETLK, at, 0, 0, 0]),
        Step::Return(0)
    );
    let (child, _) = fork(&mut s, 0);
    for (start, held) in [(3, true), (2, false), (5, true), (4, false)] {
        assert_eq!(
            lock(&mut s, child, at, a, (F_GETLK, WR, start, 1)),
            Step::Return(0)
        );
        assert_eq!(get_flock(&s, at).0 == WR, held, "byte {start}");
    }
}

#[test]
fn a_full_table_is_enolck_and_a_lock_that_needs_no_new_entry_still_works() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let at = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDWR);
    for i in 0..LOCKS as i64 {
        assert_eq!(
            lock(&mut s, 0, at, a, (F_SETLK, WR, 2 * i, 1)),
            Step::Return(0),
            "lock {i}"
        );
    }
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 1000, 1)),
        Step::Return(-ENOLCK)
    );
    // Joining two neighbours through the byte between them takes no new entry.
    assert_eq!(lock(&mut s, 0, at, a, (F_SETLK, WR, 1, 1)), Step::Return(0));
    assert_eq!(
        lock(&mut s, 0, at, a, (F_SETLK, WR, 1000, 1)),
        Step::Return(0)
    );
}

#[test]
fn a_lock_wait_is_cut_short_by_a_signal_and_flock_and_fcntl_restart_with_sa_restart() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"README.md");
    let act = rig.put(&[0; 32]);
    let mut s = rig.sentry();
    let a = open(&mut s, 0, path, O_RDONLY);
    let (child, child_pid) = fork(&mut s, 0);
    let b = open(&mut s, child, path, O_RDONLY);
    assert_eq!(flock(&mut s, 0, a, LOCK_EX), Step::Return(0));
    s.on_thread(child);
    handle(&mut s, act, SA_RESTART);
    let Step::Block(_) = flock(&mut s, child, b, LOCK_EX) else {
        panic!("the child waits");
    };
    assert_eq!(
        call(&mut s, 0, nr::KILL, [child_pid as u64, SIGUSR1, 0, 0, 0, 0]),
        0
    );
    assert_eq!(s.interrupt_due(), Some(child));
    assert_eq!(
        flock(&mut s, child, b, LOCK_EX),
        Step::Return(-errno::EINTR)
    );
    let mut r = regs();
    r.x[0] = (-errno::EINTR) as u64;
    let pc = r.pc;
    assert_eq!(
        s.deliver(&mut r, nr::FLOCK, b),
        belljar_linux::Delivery::Handled
    );
    let saved = |s: &S<'_>, off: u64| {
        u64::from_le_bytes(
            s.memory()
                .bytes(r.sp + 128 + 176 + off, 8)
                .unwrap()
                .try_into()
                .unwrap(),
        )
    };
    assert_eq!(
        (saved(&s, 264), saved(&s, 8)),
        (pc - 4, b),
        "flock is made again"
    );
}
