//! Processes (ADR 0034): `vfork` starts a child in its parent's space, `execve` gives it a space
//! of its own, its `exit_group` ends it alone, and `wait4` reaps it. The memory here is one slice,
//! so these tests see which space a process runs and what each call answers; that the spaces
//! hold different memory is tested on the hypervisor.

mod rig;

use belljar_linux::{MAX_PROCS, Memory, ProcessExit, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

const VFORK: u64 = 0x100 | 0x4000 | 17;
const WNOHANG: u64 = 1;
const ECHILD: i64 = 10;
const CHILD_STACK: u64 = STACK.0 + 0x8000;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

/// A rig with a static program written to the layer at `/bin/prog`; gives its path and argv.
fn with_program(rig: &mut Rig) -> (u64, u64, u64, usize) {
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    (buf, path, argv, program.len())
}

/// `vfork` from the thread in slot 0: the child's slot and PID.
fn vfork(s: &mut S<'_>) -> (u32, i64) {
    s.on_thread(0);
    match s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]) {
        Step::Start(t) => {
            assert!(t.vfork, "the first thread of a process");
            assert_eq!(t.stack, CHILD_STACK);
            assert_eq!(t.tls, None, "the parent's thread pointer");
            (t.slot, t.tid)
        }
        other => panic!("vfork gave {other:?}"),
    }
}

/// The parent asks its `vfork` again, as the sentry does after the child started or a wait.
fn parent_again(s: &mut S<'_>) -> Step {
    s.on_thread(0);
    s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0])
}

fn wait4(s: &mut S<'_>, pid: i64, status: u64, options: u64) -> Step {
    s.syscall(nr::WAIT4, [pid as u64, status, options, 0, 0, 0])
}

fn status_word(s: &S<'_>, at: u64) -> u32 {
    u32::from_le_bytes(s.memory().bytes(at, 4).unwrap().try_into().unwrap())
}

#[test]
fn a_vfork_child_runs_in_its_parents_space_until_execve_gives_it_its_own() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    let (slot, pid) = vfork(&mut s);
    assert_eq!((slot, pid), (1, 2));
    // The parent waits for the child to let go.
    assert!(matches!(parent_again(&mut s), Step::Block(_)));

    s.on_thread(slot);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 2);
    assert_eq!(ret(&mut s, nr::GETPPID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::GETTID, [0; 6]), 2);
    assert_eq!(s.memory().spaces(), 0b1, "one space, shared");
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(s.memory().spaces(), 0b11, "a space of its own");
    assert_eq!(s.memory().entered(), 1);
    // The parent's waiters are woken after the call.
    assert!(s.wake_due().is_some(), "the parent is woken");
    assert!(s.wake_due().is_none());

    assert_eq!(parent_again(&mut s), Step::Return(2), "the child's PID");
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::GETPPID, [0; 6]), 0);
}

#[test]
fn a_child_that_ends_is_reaped_with_its_status_and_its_space_goes() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let status = rig.put(&[0xff; 4]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(parent_again(&mut s), Step::Return(pid));

    // Still running: WNOHANG answers 0, and a wait blocks.
    assert_eq!(wait4(&mut s, -1, status, WNOHANG), Step::Return(0));
    let Step::Block(w) = wait4(&mut s, -1, status, 0) else {
        panic!("a wait for a running child blocks");
    };

    s.on_thread(slot);
    assert_eq!(
        s.syscall(nr::EXIT_GROUP, [7, 0, 0, 0, 0, 0]),
        Step::ExitProcess(ProcessExit { status: 7, stop: 0 })
    );
    let wake = s.wake_due().expect("the waiting parent is woken");
    assert_eq!(wake.addr, w.addr);

    s.on_thread(0);
    assert_eq!(wait4(&mut s, pid, status, 0), Step::Return(pid));
    assert_eq!(status_word(&s, status), 7 << 8, "WEXITSTATUS 7");
    assert_eq!(s.memory().spaces(), 0b1, "its space is dropped once reaped");
    assert_eq!(wait4(&mut s, -1, status, 0), Step::Return(-ECHILD));
}

#[test]
fn a_child_that_ends_before_execve_releases_its_parent_and_keeps_the_space() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [3, 0, 0, 0, 0, 0]),
        Step::ExitProcess(_)
    ));
    assert_eq!(parent_again(&mut s), Step::Return(pid));
    assert_eq!(wait4(&mut s, -1, 0, 0), Step::Return(pid));
    assert_eq!(s.memory().spaces(), 0b1, "the parent's space stays");
    // The parent's memory is as it was: the break answers.
    assert!(ret(&mut s, nr::BRK, [0; 6]) > 0);
}

#[test]
fn a_childs_descriptors_name_its_parents_descriptions() {
    let mut rig = Rig::new();
    let fds = rig.put(&[0; 8]);
    let byte = rig.put(b"x\0\0\0");
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::PIPE2, [fds, 0, 0, 0, 0, 0]), 0);
    let ends = s.memory().bytes(fds, 8).unwrap().to_vec();
    let (r, w) = (
        u64::from(u32::from_le_bytes(ends[0..4].try_into().unwrap())),
        u64::from(u32::from_le_bytes(ends[4..8].try_into().unwrap())),
    );
    let (slot, _) = vfork(&mut s);
    s.on_thread(slot);
    // The child closes its read end and standard output, and writes to the pipe.
    assert_eq!(ret(&mut s, nr::CLOSE, [r, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [1, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [w, byte, 1, 0, 0, 0]), 1);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    // The parent's descriptors are its own: the read end and standard output are still open.
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::CLOSE, [w, 0, 0, 0, 0, 0]), 0);
    let into = byte + 1;
    assert_eq!(ret(&mut s, nr::READ, [r, into, 1, 0, 0, 0]), 1);
    assert_eq!(s.memory().bytes(into, 1).unwrap(), b"x");
    // Every write end is closed now: the child's went with it.
    assert_eq!(ret(&mut s, nr::READ, [r, into, 1, 0, 0, 0]), 0);
    assert!(matches!(
        s.syscall(nr::WRITE, [1, byte, 1, 0, 0, 0]),
        Step::Forward { .. }
    ));
}

#[test]
fn a_process_whose_threads_run_stops_them_at_its_end() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (slot, _) = vfork(&mut s);
    s.on_thread(slot);
    let flags = belljar_linux::thread::THREAD_FLAGS;
    let Step::Start(t) = s.syscall(nr::CLONE, [flags, STACK.0 + 0x4000, 0, 0, 0, 0]) else {
        panic!("a thread of the child");
    };
    assert!(!t.vfork);
    assert_eq!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(ProcessExit {
            status: 0,
            stop: 1 << t.slot
        })
    );
    // Until the caller has stopped it, the slot is kept, and its thread is not answered.
    assert!(s.thread_ending(t.slot));
    assert!(!s.thread_ending(slot), "the caller's own slot is free");
    s.free_slots(1 << t.slot);
    assert!(!s.thread_ending(t.slot));
}

#[test]
fn the_last_thread_of_a_child_ends_the_child_and_pid_1s_ends_the_world() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (slot, _) = vfork(&mut s);
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT, [4, 0, 0, 0, 0, 0]),
        Step::ExitProcess(ProcessExit { status: 4, .. })
    ));
    s.on_thread(0);
    assert!(matches!(
        s.syscall(nr::EXIT, [5, 0, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            ..
        }
    ));
}

#[test]
fn a_world_has_sixteen_processes() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for _ in 1..MAX_PROCS {
        let (slot, _) = vfork(&mut s);
        // Each child ends before the next is started, and stays a zombie.
        s.on_thread(slot);
        assert!(matches!(
            s.syscall(nr::EXIT_GROUP, [0; 6]),
            Step::ExitProcess(_)
        ));
        assert!(matches!(parent_again(&mut s), Step::Return(_)));
    }
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]),
        Step::Return(-errno::EAGAIN)
    );
    // Reaping one frees its place.
    assert!(matches!(wait4(&mut s, -1, 0, 0), Step::Return(_)));
    assert!(matches!(
        s.syscall(nr::CLONE, [VFORK, CHILD_STACK, 0, 0, 0, 0]),
        Step::Start(_)
    ));
}

#[test]
fn what_is_not_a_vfork_or_a_wait_linux_answers_is_refused() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    // fork without CLONE_VM waits for the fourth piece.
    assert_eq!(
        s.syscall(nr::CLONE, [0x4000 | 17, 0, 0, 0, 0, 0]),
        Step::Return(-errno::ENOSYS)
    );
    assert_eq!(
        s.syscall(nr::CLONE, [VFORK, CHILD_STACK + 8, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "a stack not aligned to 16"
    );
    assert_eq!(wait4(&mut s, -1, 0, 0), Step::Return(-ECHILD), "no child");
    assert_eq!(
        wait4(&mut s, -1, 0, 0x100),
        Step::Return(-errno::EINVAL),
        "an unknown option"
    );
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    s.on_thread(0);
    assert_eq!(wait4(&mut s, pid + 1, 0, 0), Step::Return(-ECHILD));
    assert_eq!(
        wait4(&mut s, pid, PROGRAM_BASE - 4096, 0),
        Step::Return(-errno::EFAULT),
        "a status the program cannot write"
    );
    assert_eq!(wait4(&mut s, pid, 0, 0), Step::Return(pid));
}

#[test]
fn a_child_that_fails_to_start_is_undone() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (slot, _) = vfork(&mut s);
    s.thread_failed(slot);
    assert_eq!(
        wait4(&mut s, -1, 0, 0),
        Step::Return(-ECHILD),
        "no child was left"
    );
}
