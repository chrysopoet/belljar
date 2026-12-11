//! How many files a world holds open (ADR 0046, ADR 0068): `FDS` descriptors for a process and as
//! many open-file descriptions for the world, and the close-on-exec mark of each descriptor.

mod rig;

use belljar_linux::{FDS, Processes, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

const O_CLOEXEC: u64 = 0o2000000;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const FD_CLOEXEC: u64 = 1;

/// Linux's default soft limit (ADR 0068).
const _: () = assert!(FDS == 1024);
const VFORK: u64 = 0x100 | 0x4000 | 17;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

fn open(s: &mut S<'_>, path: u64, flags: u64) -> i64 {
    ret(s, nr::OPENAT, [AT_FDCWD, path, flags, 0, 0, 0])
}

#[test]
fn a_world_holds_fds_files_open_and_the_next_open_is_emfile() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    let mut fds = Vec::new();
    loop {
        let fd = open(&mut s, readme, 0);
        if fd < 0 {
            assert_eq!(fd, -errno::EMFILE);
            break;
        }
        fds.push(fd);
    }
    assert_eq!(fds.len(), FDS - 3, "the streams hold the first three");
    assert_eq!(fds.last(), Some(&(FDS as i64 - 1)));
    // Closing one makes room for exactly one.
    assert_eq!(ret(&mut s, nr::CLOSE, [100, 0, 0, 0, 0, 0]), 0);
    assert_eq!(open(&mut s, readme, 0), 100);
    assert_eq!(open(&mut s, readme, 0), -errno::EMFILE);
}

#[test]
fn the_close_on_exec_mark_is_kept_for_every_descriptor() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    let top = FDS as i64 - 1;
    for _ in 3..FDS {
        // Every descriptor with a number divisible by 7 is marked when it is opened.
        let next = (3..).find(|n| !fd_open(&mut s, *n)).unwrap();
        let flags = if next % 7 == 0 { O_CLOEXEC } else { 0 };
        assert_eq!(open(&mut s, readme, flags), next);
    }
    for fd in 3..=top {
        let marked = ret(&mut s, nr::FCNTL, [fd as u64, F_GETFD, 0, 0, 0, 0]);
        assert_eq!(marked, i64::from(fd % 7 == 0), "descriptor {fd}");
    }
    // The mark is set and cleared on the last descriptor, and the next one is not touched.
    assert_eq!(
        ret(
            &mut s,
            nr::FCNTL,
            [top as u64, F_SETFD, FD_CLOEXEC, 0, 0, 0]
        ),
        0
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [top as u64, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [top as u64 - 1, F_GETFD, 0, 0, 0, 0]),
        i64::from((top - 1) % 7 == 0)
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [top as u64, F_SETFD, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::FCNTL, [top as u64, F_GETFD, 0, 0, 0, 0]), 0);
    // A descriptor past the table is a bad one, not a mark.
    assert_eq!(
        ret(&mut s, nr::FCNTL, [FDS as u64, F_GETFD, 0, 0, 0, 0]),
        -errno::EBADF
    );
}

/// Whether `fd` is open: `fcntl(F_GETFD)` answers it, `EBADF` when it is not.
fn fd_open(s: &mut S<'_>, fd: i64) -> bool {
    ret(s, nr::FCNTL, [fd as u64, F_GETFD, 0, 0, 0, 0]) != -errno::EBADF
}

/// Opens `/README.md` until the open fails; gives the descriptors and the failure.
fn open_all(s: &mut S<'_>, path: u64) -> (Vec<i64>, i64) {
    let mut fds = Vec::new();
    loop {
        let fd = open(s, path, 0);
        if fd < 0 {
            return (fds, fd);
        }
        fds.push(fd);
    }
}

#[test]
fn the_worlds_descriptions_are_shared_by_its_processes_past_256() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    s.on_thread(0);
    for i in 0..300 {
        assert_eq!(open(&mut s, readme, 0), 3 + i);
    }
    let child = match s.syscall(nr::CLONE, [VFORK, STACK.0 + 0x8000, 0, 0, 0, 0]) {
        Step::Start(t) => t.slot,
        other => panic!("vfork gave {other:?}"),
    };
    // The child closes its copies of the parent's descriptors, whose descriptions the parent
    // still names, and opens until the world's descriptions end: 1,021 less the parent's 300.
    s.on_thread(child);
    for fd in 3..303 {
        assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
    }
    let (fds, end) = open_all(&mut s, readme);
    assert_eq!(end, -errno::EMFILE);
    assert_eq!(fds.len(), FDS - 3 - 300);
    assert_eq!((fds[0], fds[fds.len() - 1]), (3, 3 + 720));
    // Its end frees its descriptions, and the parent's 300 stay open.
    assert!(!matches!(
        s.syscall(nr::EXIT_GROUP, [0; 6]),
        Step::Return(_)
    ));
    s.on_thread(0);
    assert!(fd_open(&mut s, 302));
    let (more, end) = open_all(&mut s, readme);
    assert_eq!(end, -errno::EMFILE);
    assert_eq!(more.len(), FDS - 3 - 300);
    assert_eq!(more[0], 303);
}

#[test]
fn a_table_of_zeroes_is_a_table_of_free_entries_for_one_sentry_after_another() {
    // The guest keeps the table in `.bss`, zeroes (ADR 0064, ADR 0068).
    // SAFETY: every entry of a `Processes` is valid as zeroes: a free process, free signals, a
    // free lock and a free description, each tag 0.
    let mut table: Box<Processes> = unsafe { Box::new_zeroed().assume_init() };
    let mut rig = Rig::new();
    let readme = rig.cstr(b"/README.md");
    core::mem::swap(&mut rig.table, &mut table);
    for _ in 0..2 {
        let mut s = rig.sentry();
        let (fds, end) = open_all(&mut s, readme);
        assert_eq!(end, -errno::EMFILE);
        assert_eq!(fds.len(), FDS - 3, "the streams are open, and nothing else");
        assert_eq!(fds[0], 3);
    }
}
