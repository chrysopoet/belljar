//! How many files a world holds open (ADR 0046): `FDS` descriptors for a process and as many
//! open-file descriptions for the world, and the close-on-exec mark of each descriptor.

mod rig;

use belljar_linux::{FDS, Sentry, SliceMemory, errno, nr};
use rig::*;

const O_CLOEXEC: u64 = 0o2000000;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const FD_CLOEXEC: u64 = 1;

/// More than a build's tools need at once: `ld` alone opens dozens.
const _: () = assert!(FDS > 64);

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
