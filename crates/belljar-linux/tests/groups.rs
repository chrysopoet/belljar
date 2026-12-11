//! Process groups and sessions (ADR 0062): a child starts in its parent's, `setsid` and
//! `setpgid` follow Linux's rules, and `kill` and `wait4` find the processes of a group.

mod rig;

use belljar_linux::{Memory, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const FORK: u64 = 17;
const VFORK: u64 = 0x100 | 0x4000 | 17;
const CHILD_STACK: u64 = STACK.0 + 0x8000;
const WNOHANG: u64 = 1;
const ECHILD: i64 = 10;
const EPERM: i64 = 1;
const EACCES: i64 = 13;
const SIGUSR1: u64 = 10;

/// `fork` from PID 1's thread: the child's slot and PID.
fn fork(s: &mut S<'_>) -> (u32, i64) {
    s.on_thread(0);
    match s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]) {
        Step::Start(t) => (t.slot, t.tid),
        other => panic!("fork gave {other:?}"),
    }
}

fn call(s: &mut S<'_>, slot: u32, nr: u64, args: [u64; 6]) -> i64 {
    s.on_thread(slot);
    ret(s, nr, args)
}

fn pid(p: i64) -> u64 {
    p as u64
}

#[test]
fn a_child_starts_in_its_parents_group_and_session_and_setsid_gives_it_its_own() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (child, c) = fork(&mut s);
    assert_eq!(c, 2);
    assert_eq!(call(&mut s, child, nr::GETPGID, [0; 6]), 1);
    assert_eq!(call(&mut s, child, nr::GETSID, [0; 6]), 1);
    assert_eq!(call(&mut s, 0, nr::GETPGID, [pid(c), 0, 0, 0, 0, 0]), 1);
    // git's `daemonize`: the child of a fork leads a new session and group.
    assert_eq!(call(&mut s, child, nr::SETSID, [0; 6]), c);
    assert_eq!(call(&mut s, child, nr::GETPGID, [0; 6]), c);
    assert_eq!(call(&mut s, child, nr::GETSID, [0; 6]), c);
    assert_eq!(call(&mut s, 0, nr::GETSID, [pid(c), 0, 0, 0, 0, 0]), c);
    assert_eq!(call(&mut s, 0, nr::GETSID, [0; 6]), 1, "the parent's stays");
    // A leader cannot start another session, nor leave its group.
    assert_eq!(call(&mut s, child, nr::SETSID, [0; 6]), -EPERM);
    assert_eq!(call(&mut s, child, nr::SETPGID, [0; 6]), -EPERM);
    assert_eq!(
        call(&mut s, 0, nr::GETPGID, [99, 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );
    assert_eq!(
        call(&mut s, 0, nr::GETSID, [99, 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );
    // An int: the upper half of the register is not read.
    let high = (1u64 << 32) | pid(c);
    assert_eq!(call(&mut s, 0, nr::GETSID, [high, 0, 0, 0, 0, 0]), c);
}

#[test]
fn setpgid_moves_the_caller_or_its_child_into_a_group_of_its_session() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (a_slot, a) = fork(&mut s);
    let (b_slot, b) = fork(&mut s);
    // A shell's job control: the parent puts its first child in a group of its own, and the next
    // child in the same group.
    assert_eq!(call(&mut s, 0, nr::SETPGID, [pid(a), 0, 0, 0, 0, 0]), 0);
    assert_eq!(call(&mut s, 0, nr::GETPGID, [pid(a), 0, 0, 0, 0, 0]), a);
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [pid(b), pid(a), 0, 0, 0, 0]),
        0
    );
    assert_eq!(call(&mut s, b_slot, nr::GETPGID, [0; 6]), a);
    // A group that does not exist, a negative group, a process that is not there.
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [pid(b), 77, 0, 0, 0, 0]),
        -EPERM
    );
    assert_eq!(
        call(
            &mut s,
            0,
            nr::SETPGID,
            [pid(b), u32::MAX as u64, 0, 0, 0, 0]
        ),
        -errno::EINVAL
    );
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [99, 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );
    // Only the caller or its child: a sibling and the parent are not.
    assert_eq!(
        call(&mut s, a_slot, nr::SETPGID, [pid(b), 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );
    assert_eq!(
        call(&mut s, a_slot, nr::SETPGID, [1, 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );
    // The child moves itself back into its parent's group.
    assert_eq!(call(&mut s, b_slot, nr::SETPGID, [0, 1, 0, 0, 0, 0]), 0);
    assert_eq!(call(&mut s, b_slot, nr::GETPGID, [0; 6]), 1);
    // A child in another session is the parent's no longer to move.
    assert_eq!(call(&mut s, b_slot, nr::SETSID, [0; 6]), b);
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [pid(b), pid(a), 0, 0, 0, 0]),
        -EPERM
    );
    // A session leader stays, and a group of another session is not joined.
    assert_eq!(
        call(&mut s, a_slot, nr::SETPGID, [0, pid(b), 0, 0, 0, 0]),
        -EPERM
    );
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [0; 6]),
        -EPERM,
        "PID 1 leads its session"
    );
}

#[test]
fn a_child_that_has_called_execve_stays_in_its_group() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    s.on_thread(0);
    let Step::Start(t) = s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) else {
        panic!("vfork");
    };
    s.on_thread(t.slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(
        call(&mut s, 0, nr::SETPGID, [pid(t.tid), 0, 0, 0, 0, 0]),
        -EACCES
    );
    // It may still move itself.
    assert_eq!(call(&mut s, t.slot, nr::SETPGID, [0; 6]), 0);
    assert_eq!(
        call(&mut s, 0, nr::GETPGID, [pid(t.tid), 0, 0, 0, 0, 0]),
        t.tid
    );
}

#[test]
fn kill_and_wait4_name_a_group() {
    let mut rig = Rig::new();
    let set = rig.put(&(1u64 << (SIGUSR1 - 1)).to_le_bytes());
    let pending = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    // SIGUSR1 blocked, so it stays pending where it was sent; the children inherit the mask.
    assert_eq!(call(&mut s, 0, nr::RT_SIGPROCMASK, [0, set, 0, 8, 0, 0]), 0);
    let (a_slot, a) = fork(&mut s);
    let (b_slot, b) = fork(&mut s);
    assert_eq!(call(&mut s, 0, nr::SETPGID, [pid(a), 0, 0, 0, 0, 0]), 0);

    let pending_of = |s: &mut S<'_>, slot: u32| {
        assert_eq!(
            call(s, slot, nr::RT_SIGPENDING, [pending, 8, 0, 0, 0, 0]),
            0
        );
        u64::from_le_bytes(s.memory().bytes(pending, 8).unwrap().try_into().unwrap())
    };
    // To group a: only a.
    assert_eq!(call(&mut s, 0, nr::KILL, [pid(-a), SIGUSR1, 0, 0, 0, 0]), 0);
    assert_ne!(pending_of(&mut s, a_slot), 0);
    assert_eq!(pending_of(&mut s, b_slot), 0);
    assert_eq!(pending_of(&mut s, 0), 0);
    // To the caller's group: b and the caller, not a.
    assert_eq!(call(&mut s, a_slot, nr::KILL, [0, 0, 0, 0, 0, 0]), 0);
    assert_eq!(call(&mut s, 0, nr::KILL, [0, SIGUSR1, 0, 0, 0, 0]), 0);
    assert_ne!(pending_of(&mut s, b_slot), 0);
    assert_ne!(pending_of(&mut s, 0), 0);
    // A group no process is in.
    assert_eq!(
        call(&mut s, 0, nr::KILL, [pid(-77), 0, 0, 0, 0, 0]),
        -errno::ESRCH
    );

    // Both end; a wait for the caller's group finds b, one for group a finds a.
    for slot in [a_slot, b_slot] {
        s.on_thread(slot);
        assert!(matches!(
            s.syscall(nr::EXIT_GROUP, [0; 6]),
            Step::ExitProcess(_)
        ));
    }
    s.on_thread(0);
    let wait = |s: &mut S<'_>, p: i64| s.syscall(nr::WAIT4, [pid(p), 0, WNOHANG, 0, 0, 0]);
    assert_eq!(
        wait(&mut s, -77),
        Step::Return(-ECHILD),
        "no child in that group"
    );
    assert_eq!(wait(&mut s, 0), Step::Return(b));
    assert_eq!(
        wait(&mut s, 0),
        Step::Return(-ECHILD),
        "no other child in its group"
    );
    assert_eq!(wait(&mut s, -a), Step::Return(a));
    assert_eq!(wait(&mut s, -1), Step::Return(-ECHILD));
}
