//! Processes: `vfork` starts a child in its parent's space, `execve` gives it a space
//! of its own, its `exit_group` ends it alone, and `wait4` reaps it. The memory here is one slice,
//! so these tests see which space a process runs and what each call answers; that the spaces
//! hold different memory is tested on the hypervisor.

mod rig;

use poet_vm_linux::{MAX_PROCS, Memory, ProcessExit, Sentry, SliceMemory, Step, errno, nr};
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
fn proc_tracks_exec_exit_and_reaping_without_following_a_reused_slot() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let stat = rig.cstr(b"/proc/2/stat");
    let out = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(parent_again(&mut s), Step::Return(pid));
    let open = [AT_FDCWD, stat, O_RDONLY, 0, 0, 0];
    let fd = ret(&mut s, nr::OPENAT, open) as u64;
    let read = [fd, out, 256, 0, 0, 0];
    assert!(ret(&mut s, nr::PREAD64, read) > 0);
    assert!(
        s.memory()
            .bytes(out, 256)
            .unwrap()
            .starts_with(b"2 (prog) R 1 ")
    );
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    s.on_thread(0);
    assert!(ret(&mut s, nr::PREAD64, read) > 0);
    assert!(
        s.memory()
            .bytes(out, 256)
            .unwrap()
            .starts_with(b"2 (prog) Z 1 ")
    );
    assert_eq!(wait4(&mut s, pid, 0, 0), Step::Return(pid));
    assert_eq!(ret(&mut s, nr::OPENAT, open), -errno::ENOENT);
    let (next, new_pid) = vfork(&mut s);
    assert_eq!(next, slot);
    assert_ne!(new_pid, pid);
    s.on_thread(next);
    assert_eq!(ret(&mut s, nr::PREAD64, read), -errno::ESRCH);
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
    let flags = poet_vm_linux::thread::THREAD_FLAGS;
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
fn a_process_with_threads_running_is_not_reaped_until_they_have_stopped() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    let flags = poet_vm_linux::thread::THREAD_FLAGS;
    let Step::Start(t) = s.syscall(nr::CLONE, [flags, STACK.0 + 0x4000, 0, 0, 0, 0]) else {
        panic!("a thread of the child");
    };
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    // The thread still runs in the child's memory, which another process could be given: the
    // child has not ended for its parent, and its memory is still its own.
    s.on_thread(0);
    assert_eq!(
        wait4(&mut s, -1, 0, 1),
        Step::Return(0),
        "a child still there, not ended"
    );
    assert!(matches!(wait4(&mut s, pid, 0, 0), Step::Block(_)));
    assert!(s.wake_due().is_none());
    s.free_slots(1 << t.slot);
    assert!(
        s.wake_due().is_some(),
        "the parent's wait is woken when the child ends"
    );
    assert_eq!(wait4(&mut s, -1, 0, 1), Step::Return(pid));
}

#[test]
fn a_signal_ends_a_forked_process_with_a_thread_again_and_again() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for round in 0..6u64 {
        let c = fork(&mut s, GLIBC_FORK, 0, 0);
        s.on_thread(c.slot);
        let flags = poet_vm_linux::thread::THREAD_FLAGS;
        let Step::Start(t) = s.syscall(
            nr::CLONE,
            [flags, STACK.0 + 0x4000 + round * 0x100, 0, 0, 0, 0],
        ) else {
            panic!("a thread of the child");
        };
        s.on_thread(0);
        let Step::Stop(mask) = s.syscall(nr::KILL, [c.tid as u64, 9, 0, 0, 0, 0]) else {
            panic!("round {round}: the kill should stop the child's threads");
        };
        assert_eq!(mask, (1 << c.slot) | (1 << t.slot), "round {round}");
        s.free_slots(mask);
        assert_eq!(
            wait4(&mut s, c.tid, 0, 0),
            Step::Return(c.tid),
            "round {round}"
        );
        assert_eq!(s.threads(), 1, "round {round}");
    }
}

#[test]
fn a_late_start_confirmation_cannot_stop_a_different_process() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let first = fork(&mut s, GLIBC_FORK, 0, 0);
    s.thread_starting(first.slot);
    // The host can run the child before its creator gets the start reply.
    s.on_thread(first.slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    s.on_thread(0);
    let second = fork(&mut s, GLIBC_FORK, 0, 0);
    s.thread_starting(second.slot);
    let Step::Stop(mask) = s.syscall(nr::KILL, [second.tid as u64, 9, 0, 0, 0, 0]) else {
        panic!("stop the second child");
    };
    assert_eq!(s.thread_started(first.slot), 0);
    assert_eq!(s.free_slots(mask), mask);
    assert_eq!(s.thread_started(second.slot), mask);
    assert_eq!(s.free_slots(mask), 0);
    assert_eq!(wait4(&mut s, first.tid, 0, 0), Step::Return(first.tid));
    assert_eq!(wait4(&mut s, second.tid, 0, 0), Step::Return(second.tid));
    assert_eq!(fork(&mut s, GLIBC_FORK, 0, 0).slot, first.slot);
}

#[test]
fn a_fork_reply_cannot_clear_a_spinning_threads_start() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let first = fork(&mut s, GLIBC_FORK, 0, 0);
    s.thread_starting(first.slot);
    let second = fork(&mut s, GLIBC_FORK, 0, 0);
    s.on_thread(first.slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    s.on_thread(second.slot);
    let flags = poet_vm_linux::thread::THREAD_FLAGS;
    let Step::Start(spin) = s.syscall(nr::CLONE, [flags, STACK.0 + 0x4000, 0, 0, 0, 0]) else {
        panic!("start a spinning thread");
    };
    s.thread_starting(spin.slot);
    assert_eq!(s.thread_started(spin.slot), 0);
    let Step::ExitProcess(exit) = s.syscall(nr::EXIT_GROUP, [0; 6]) else {
        panic!("stop the spinning thread");
    };
    s.on_thread(0);
    // A stale stop here could reach the next occupant after free_slots.
    assert_eq!(s.thread_started(first.slot), 0);
    assert!(matches!(wait4(&mut s, second.tid, 0, 0), Step::Block(_)));
    assert_ne!(spin.slot, first.slot);
    assert_eq!(s.free_slots(exit.stop), 0);
    assert!(s.wake_due().is_some());
    assert_eq!(wait4(&mut s, second.tid, 0, 0), Step::Return(second.tid));
}

#[test]
fn a_process_ended_while_its_thread_is_being_started_ends_when_that_thread_has_stopped() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    // Another process that goes on running through every round.
    let d = fork(&mut s, GLIBC_FORK, 0, 0);
    s.thread_starting(d.slot);
    assert_eq!(s.thread_started(d.slot), 0);
    for round in 0..6u64 {
        s.on_thread(0);
        let c = fork(&mut s, GLIBC_FORK, 0, 0);
        s.thread_starting(c.slot);
        assert_eq!(s.thread_started(c.slot), 0);
        s.on_thread(c.slot);
        let flags = poet_vm_linux::thread::THREAD_FLAGS;
        let Step::Start(t) = s.syscall(
            nr::CLONE,
            [flags, STACK.0 + 0x4000 + round * 0x100, 0, 0, 0, 0],
        ) else {
            panic!("a thread of the child");
        };
        // The host has not run the new thread yet when PID 1 kills the child.
        s.thread_starting(t.slot);
        s.on_thread(0);
        let Step::Stop(mask) = s.syscall(nr::KILL, [c.tid as u64, 9, 0, 0, 0, 0]) else {
            panic!("round {round}: the kill should stop the child's threads");
        };
        assert_eq!(mask, (1 << c.slot) | (1 << t.slot), "round {round}");
        // The host stops what runs; the thread it is still starting keeps its slot, and the
        // child does not end yet.
        assert_eq!(s.free_slots(mask), 1 << t.slot, "round {round}");
        assert_eq!(s.threads(), 3, "round {round}");
        assert!(
            matches!(wait4(&mut s, c.tid, 0, 1), Step::Return(0)),
            "round {round}: the child must not be reaped before its thread has stopped"
        );
        // The host started it, and sees the process ended: it stops the thread, and the slot is
        // free.
        assert_eq!(s.thread_started(t.slot), 1 << t.slot, "round {round}");
        assert_eq!(s.free_slots(1 << t.slot), 0, "round {round}");
        assert_eq!(
            wait4(&mut s, c.tid, 0, 0),
            Step::Return(c.tid),
            "round {round}"
        );
        assert_eq!(s.threads(), 2, "round {round}");
    }
}

#[test]
fn a_thread_of_a_process_a_signal_ended_has_no_signal_due() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let c = fork(&mut s, GLIBC_FORK, 0, 0);
    s.on_thread(0);
    let Step::Stop(mask) = s.syscall(nr::KILL, [c.tid as u64, 9, 0, 0, 0, 0]) else {
        panic!("the kill should stop the child's thread");
    };
    // The child's thread is in a call when it is killed; its answer must not deliver the signal
    // as the end of whichever process is loaded (it would end PID 1, and so the world).
    s.on_thread(c.slot);
    assert!(s.thread_ending(c.slot));
    assert!(!s.signal_due());
    s.free_slots(mask);
}

#[test]
fn a_thread_the_host_cannot_start_in_an_ended_process_lets_the_process_end() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let c = fork(&mut s, GLIBC_FORK, 0, 0);
    s.on_thread(c.slot);
    let Step::Start(t) = s.syscall(
        nr::CLONE,
        [
            poet_vm_linux::thread::THREAD_FLAGS,
            STACK.0 + 0x4000,
            0,
            0,
            0,
            0,
        ],
    ) else {
        panic!("a thread of the child");
    };
    s.thread_starting(t.slot);
    s.on_thread(0);
    let Step::Stop(mask) = s.syscall(nr::KILL, [c.tid as u64, 9, 0, 0, 0, 0]) else {
        panic!("the kill should stop the child's threads");
    };
    assert_eq!(s.free_slots(mask), 1 << t.slot);
    assert!(matches!(wait4(&mut s, c.tid, 0, 0), Step::Block(_)));
    s.thread_failed(t.slot);
    assert!(s.wake_due().is_some());
    assert_eq!(wait4(&mut s, c.tid, 0, 0), Step::Return(c.tid));
    assert_eq!(s.threads(), 1);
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
fn a_world_asks_for_the_spaces_records_only_when_a_process_needs_a_space() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    // One process, then a child sharing its space: no record is needed.
    let (slot, _) = vfork(&mut s);
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    assert!(matches!(parent_again(&mut s), Step::Return(_)));
    assert!(matches!(wait4(&mut s, -1, 0, 0), Step::Return(_)));
    assert_eq!(s.memory().records_asked(), 0);
    // A fork makes a space of its own, and its record is the memory's.
    fork(&mut s, FORK, 0, 0);
    assert!(s.memory().records_asked() > 0);
}

#[test]
fn a_world_has_64_processes() {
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
    // CLONE_VFORK without CLONE_VM is neither a fork nor a vfork.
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

// fork. What the hypervisor adds, that the two spaces hold the same bytes until one
// writes, is tested in `poet-vm-hvf/tests/fork.rs`.

const FORK: u64 = 17;
/// What glibc's `fork` passes: `CLONE_CHILD_SETTID | CLONE_CHILD_CLEARTID | SIGCHLD`.
const GLIBC_FORK: u64 = 0x100_0000 | 0x20_0000 | 17;

/// `fork` from the thread in slot 0: the child's thread.
fn fork(s: &mut S<'_>, flags: u64, ptid: u64, ctid: u64) -> poet_vm_linux::NewThread {
    s.on_thread(0);
    match s.syscall(nr::CLONE, [flags, 0, ptid, 0, ctid, 0]) {
        Step::Start(t) => t,
        other => panic!("fork gave {other:?}"),
    }
}

#[test]
fn a_fork_child_has_a_copy_of_its_parents_space_and_the_parent_goes_on() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let t = fork(&mut s, FORK, 0, 0);
    assert_eq!((t.slot, t.tid), (1, 2));
    assert!(!t.vfork, "the parent does not wait for a fork");
    assert_eq!(t.space, Some(1), "a space of its own, made by fork_space");
    assert_eq!(t.stack, 0, "the parent's stack pointer");
    assert_eq!(s.memory().forked(), 1);
    assert_eq!(s.memory().spaces(), 0b11);
    s.on_thread(t.slot);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 2);
    assert_eq!(ret(&mut s, nr::GETPPID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::GETTID, [0; 6]), 2);
    // The parent is asked nothing again: its call has its answer, the child's PID, from the caller.
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert_eq!(
        wait4(&mut s, -1, 0, WNOHANG),
        Step::Return(0),
        "a running child"
    );
}

#[test]
fn glibcs_fork_writes_the_child_id_word_in_the_child_and_the_parent_one_in_the_parent() {
    let mut rig = Rig::new();
    let (ptid, ctid) = (rig.put(&[0; 4]), rig.put(&[0; 4]));
    let mut s = rig.sentry();
    let entries = s.memory().entries();
    let t = fork(&mut s, GLIBC_FORK | 0x10_0000, ptid, ctid);
    assert_eq!(status_word(&s, ctid), 2, "CLONE_CHILD_SETTID");
    assert_eq!(status_word(&s, ptid), 2, "CLONE_PARENT_SETTID");
    assert_eq!(t.space, Some(1));
    // The child's word was written with the processor in the child's space, and it came back.
    assert_eq!(s.memory().entries(), entries + 2);
    assert_eq!(s.memory().entered(), 0, "the parent's space again");
    // A word the program does not map is not written, and the fork goes on, as on Linux.
    s.on_thread(0);
    assert!(matches!(
        s.syscall(nr::CLONE, [GLIBC_FORK, 0, 0, 0, 8, 0]),
        Step::Start(_)
    ));
}

#[test]
fn a_fork_child_has_one_thread_and_a_copy_of_the_descriptors() {
    let mut rig = Rig::new();
    let byte = rig.put(b"x");
    let fds = rig.put(&[0; 8]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::PIPE2, [fds, 0, 0, 0, 0, 0]), 0);
    let r = u64::from(status_word(&s, fds));
    let w = u64::from(status_word(&s, fds + 4));
    // A second thread of the parent runs on; the child gets only the thread that forked.
    s.on_thread(0);
    let Step::Start(second) = s.syscall(
        nr::CLONE,
        [
            poet_vm_linux::thread::THREAD_FLAGS,
            STACK.0 + 0x4000,
            0,
            0,
            0,
            0,
        ],
    ) else {
        panic!("a thread");
    };
    s.on_thread(second.slot);
    let t = fork(&mut s, FORK, 0, 0);
    assert_eq!(s.threads(), 3, "the parent's two and the child's one");
    s.on_thread(t.slot);
    assert_eq!(ret(&mut s, nr::WRITE, [w, byte, 1, 0, 0, 0]), 1);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::ExitProcess(_)
    ));
    // The parent's descriptors are its own: the child's close of its write end left the parent's.
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::CLOSE, [w, 0, 0, 0, 0, 0]), 0);
    let into = byte + 1;
    assert_eq!(ret(&mut s, nr::READ, [r, into, 1, 0, 0, 0]), 1);
    assert_eq!(s.memory().bytes(into, 1).unwrap(), b"x");
}

#[test]
fn a_fork_child_that_ends_is_reaped_and_its_space_goes() {
    let mut rig = Rig::new();
    let status = rig.put(&[0xff; 4]);
    let mut s = rig.sentry();
    let t = fork(&mut s, FORK, 0, 0);
    let Step::Block(w) = wait4(&mut s, -1, status, 0) else {
        panic!("a wait for a running child blocks");
    };
    s.on_thread(t.slot);
    assert_eq!(
        s.syscall(nr::EXIT_GROUP, [3, 0, 0, 0, 0, 0]),
        Step::ExitProcess(ProcessExit { status: 3, stop: 0 })
    );
    assert_eq!(s.wake_due().expect("the parent is woken").addr, w.addr);
    s.on_thread(0);
    assert_eq!(wait4(&mut s, t.tid, status, 0), Step::Return(t.tid));
    assert_eq!(status_word(&s, status), 3 << 8);
    assert_eq!(s.memory().spaces(), 0b1, "its copy goes once it is reaped");
}

#[test]
fn a_fork_child_keeps_its_space_through_execve() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    let t = fork(&mut s, FORK, 0, 0);
    s.on_thread(t.slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(
        s.memory().spaces(),
        0b11,
        "no third space: the copy is its own"
    );
    assert_eq!(s.memory().forked(), 1);
}

#[test]
fn what_a_fork_is_refused_for() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for flags in [FORK | 0x200, FORK | 0x400, FORK | 0x2000_0000, 1] {
        assert_eq!(
            s.syscall(nr::CLONE, [flags, 0, 0, 0, 0, 0]),
            Step::Return(-errno::ENOSYS),
            "{flags:#x}"
        );
    }
    assert_eq!(
        s.syscall(nr::CLONE, [FORK, 8, 0, 0, 0, 0]),
        Step::Return(-errno::EINVAL),
        "a stack not aligned to 16"
    );
    assert_eq!(s.memory().forked(), 0, "nothing was made");
    assert_eq!(wait4(&mut s, -1, 0, 0), Step::Return(-ECHILD));
}

#[test]
fn a_fork_with_no_process_or_no_space_left_is_refused_and_leaves_nothing() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    // Spaces are the limit here as well as processes: the memory names 16 and the first is taken.
    for _ in 1..MAX_PROCS {
        let t = fork(&mut s, FORK, 0, 0);
        s.on_thread(t.slot);
        assert!(matches!(
            s.syscall(nr::EXIT_GROUP, [0; 6]),
            Step::ExitProcess(_)
        ));
    }
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]),
        Step::Return(-errno::EAGAIN),
        "sixteen processes"
    );
    // Reaping one frees its process and its space.
    assert!(matches!(wait4(&mut s, -1, 0, 0), Step::Return(_)));
    assert!(matches!(
        s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]),
        Step::Start(_)
    ));
}

#[test]
fn a_fork_child_that_fails_to_start_is_undone_with_its_space() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let t = fork(&mut s, FORK, 0, 0);
    assert_eq!(s.memory().spaces(), 0b11);
    s.thread_failed(t.slot);
    assert_eq!(s.memory().spaces(), 0b1, "the copy went with the process");
    assert_eq!(wait4(&mut s, -1, 0, 0), Step::Return(-ECHILD));
    assert_eq!(s.threads(), 1);
    // The place is free for the next.
    assert!(matches!(
        s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]),
        Step::Start(_)
    ));
}

const P_ALL: u64 = 0;
const P_PID: u64 = 1;
const P_PGID: u64 = 2;
const WEXITED: u64 = 4;
const WNOWAIT: u64 = 0x0100_0000;
const SIGCHLD: i32 = 17;
const CLD_EXITED: i32 = 1;
const CLD_KILLED: i32 = 2;
/// `siginfo_t` on aarch64.
const SIGINFO_SIZE: usize = 128;

fn waitid(s: &mut S<'_>, which: u64, upid: i64, info: u64, options: u64) -> Step {
    s.syscall(nr::WAITID, [which, upid as u64, info, options, 0, 0])
}

/// The fields of a `siginfo`: `si_signo`, `si_pid`, `si_code` and `si_status`.
fn siginfo(s: &S<'_>, at: u64) -> (i32, i32, i32, i32) {
    let b = s.memory().bytes(at, SIGINFO_SIZE).unwrap();
    let word = |o: usize| i32::from_le_bytes(b[o..o + 4].try_into().unwrap());
    (word(0), word(16), word(8), word(24))
}

/// A child that ran `path` and ends with `code`, as its parent sees it: its PID.
fn ended_child(s: &mut S<'_>, path: u64, buf: u64, argv: u64, len: usize, code: u64) -> i64 {
    write_file(s, path, buf, len, 0o755);
    let (slot, pid) = vfork(s);
    s.on_thread(slot);
    exec(s, path, argv, 0).expect("execve");
    assert_eq!(parent_again(s), Step::Return(pid));
    s.on_thread(slot);
    assert!(matches!(
        s.syscall(nr::EXIT_GROUP, [code, 0, 0, 0, 0, 0]),
        Step::ExitProcess(_)
    ));
    pid
}

#[test]
fn waitid_reports_an_ended_child_in_a_siginfo_and_reaps_it() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let info = rig.put(&[0xff; SIGINFO_SIZE]);
    let mut s = rig.sentry();
    let pid = ended_child(&mut s, path, buf, argv, len, 7);
    s.on_thread(0);
    assert_eq!(waitid(&mut s, P_PID, pid, info, WEXITED), Step::Return(0));
    assert_eq!(
        siginfo(&s, info),
        (SIGCHLD, pid as i32, CLD_EXITED, 7),
        "SIGCHLD, the child's PID, CLD_EXITED with its status"
    );
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, WEXITED),
        Step::Return(-ECHILD),
        "reaped, so no child is left"
    );
}

#[test]
fn waitid_with_wnowait_leaves_the_child_to_be_waited_for_again() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let info = rig.put(&[0; SIGINFO_SIZE]);
    let mut s = rig.sentry();
    let pid = ended_child(&mut s, path, buf, argv, len, 3);
    s.on_thread(0);
    assert_eq!(
        waitid(&mut s, P_PGID, 0, info, WEXITED | WNOWAIT),
        Step::Return(0),
        "the caller's group holds the child"
    );
    assert_eq!(siginfo(&s, info), (SIGCHLD, pid as i32, CLD_EXITED, 3));
    assert_eq!(
        waitid(&mut s, P_PID, pid, info, WEXITED),
        Step::Return(0),
        "still there for the next wait"
    );
    assert_eq!(siginfo(&s, info), (SIGCHLD, pid as i32, CLD_EXITED, 3));
    assert_eq!(
        waitid(&mut s, P_PID, pid, info, WEXITED),
        Step::Return(-ECHILD)
    );
}

#[test]
fn waitid_with_nohang_gives_zero_and_a_zeroed_siginfo() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let info = rig.put(&[0xff; SIGINFO_SIZE]);
    let mut s = rig.sentry();
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, WEXITED | WNOHANG),
        Step::Return(-ECHILD),
        "no child at all"
    );
    write_file(&mut s, path, buf, len, 0o755);
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(parent_again(&mut s), Step::Return(pid));
    s.on_thread(0);
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, WEXITED | WNOHANG),
        Step::Return(0),
        "the child is still running"
    );
    assert!(
        s.memory()
            .bytes(info, SIGINFO_SIZE)
            .unwrap()
            .iter()
            .all(|&b| b == 0),
        "no child ended, so the siginfo is all zeroes"
    );
    assert!(matches!(
        waitid(&mut s, P_ALL, 0, info, WEXITED),
        Step::Block(_)
    ));
}

#[test]
fn waitid_reports_a_child_killed_by_a_signal_as_cld_killed() {
    const SIGKILL: u64 = 9;
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let info = rig.put(&[0; SIGINFO_SIZE]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, len, 0o755);
    let (slot, pid) = vfork(&mut s);
    s.on_thread(slot);
    exec(&mut s, path, argv, 0).expect("execve");
    assert_eq!(parent_again(&mut s), Step::Return(pid));
    s.on_thread(0);
    assert_eq!(
        s.syscall(nr::KILL, [pid as u64, SIGKILL, 0, 0, 0, 0]),
        Step::Stop(1 << slot)
    );
    s.free_slots(1 << slot);
    assert_eq!(waitid(&mut s, P_PID, pid, info, WEXITED), Step::Return(0));
    assert_eq!(
        siginfo(&s, info),
        (SIGCHLD, pid as i32, CLD_KILLED, SIGKILL as i32),
        "CLD_KILLED with the signal"
    );
}

#[test]
fn waitid_refuses_what_linux_refuses() {
    let mut rig = Rig::new();
    let (buf, path, argv, len) = with_program(&mut rig);
    let info = rig.put(&[0; SIGINFO_SIZE]);
    let mut s = rig.sentry();
    let pid = ended_child(&mut s, path, buf, argv, len, 0);
    s.on_thread(0);
    assert_eq!(
        waitid(&mut s, 9, 0, info, WEXITED),
        Step::Return(-errno::EINVAL),
        "an unknown which"
    );
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, 0),
        Step::Return(-errno::EINVAL),
        "none of WEXITED, WSTOPPED or WCONTINUED"
    );
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, WEXITED | 0x100),
        Step::Return(-errno::EINVAL),
        "an unknown option"
    );
    assert_eq!(
        waitid(&mut s, P_ALL, 0, PROGRAM_BASE - 4096, WEXITED),
        Step::Return(-errno::EFAULT),
        "a siginfo the program cannot write"
    );
    assert_eq!(
        waitid(&mut s, P_ALL, 0, info, WEXITED),
        Step::Return(0),
        "the failed calls reaped nothing"
    );
    assert_eq!(siginfo(&s, info).1, pid as i32);
}
