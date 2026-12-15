//! What a process may ask about itself and the small calls a build makes:
//! `/proc/self/exe`, `getrusage`, `linkat` and `fchown`.

mod rig;

use belljar_linux::{Memory, Sentry, SliceMemory, errno, nr};
use rig::*;

const EPERM: i64 = 1;
const RUSAGE_SELF: u64 = 0;
const RUSAGE_CHILDREN: u64 = -1i64 as u64;
const RUSAGE_THREAD: u64 = 1;
const RUSAGE_SIZE: usize = 144;
const NO_CHANGE: u64 = u32::MAX as u64;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

fn readlink(s: &mut S<'_>, path: u64, buf: u64, size: u64) -> i64 {
    ret(s, nr::READLINKAT, [AT_FDCWD, path, buf, size, 0, 0])
}

/// After `execve` the old memory is gone: a page of the new program holds the path and a buffer.
fn after_exec(s: &mut S<'_>) -> (u64, u64) {
    let page = ret(s, nr::MMAP, [0, 4096, 3, 0x22, u64::MAX, 0]) as u64;
    let me = b"/proc/self/exe\0";
    s.memory_mut()
        .bytes_mut(page, me.len())
        .unwrap()
        .copy_from_slice(me);
    (page, page + 256)
}

fn text(s: &S<'_>, at: u64, n: usize) -> String {
    String::from_utf8(s.memory().bytes(at, n).unwrap().to_vec()).unwrap()
}

#[test]
fn proc_self_exe_is_the_path_of_the_program_execve_loaded() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let argv = rig.vector(&[b"prog"]);
    let me = rig.cstr(b"/proc/self/exe");
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    // The first program of a world was loaded by the host, which names no path.
    assert_eq!(readlink(&mut s, me, out, 64), -errno::ENOENT);
    write_file(&mut s, path, buf, program.len(), 0o755);
    exec(&mut s, path, argv, 0).expect("execve");
    let (me, out) = after_exec(&mut s);
    let n = readlink(&mut s, me, out, 64);
    assert_eq!(n, 9, "no end is written");
    assert_eq!(text(&s, out, 9), "/bin/prog");
    // A short buffer cuts the path, as readlink does.
    assert_eq!(readlink(&mut s, me, out, 4), 4);
    assert_eq!(text(&s, out, 4), "/bin");
    assert_eq!(readlink(&mut s, me, out, 0), -errno::EINVAL);
    assert_eq!(readlink(&mut s, me, 0x10, 64), -errno::EFAULT);
    assert_eq!(readlink(&mut s, me, out, 64), 9, "and it is still there");
}

#[test]
fn proc_self_exe_follows_a_relative_execve() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let relative = rig.cstr(b"prog");
    let bin = rig.cstr(b"/bin");
    let argv = rig.vector(&[b"prog"]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    assert_eq!(ret(&mut s, nr::CHDIR, [bin, 0, 0, 0, 0, 0]), 0);
    exec(&mut s, relative, argv, 0).expect("execve of a relative name");
    let (me, out) = after_exec(&mut s);
    assert_eq!(readlink(&mut s, me, out, 64), 9);
    assert_eq!(text(&s, out, 9), "/bin/prog");
}

#[test]
fn other_paths_of_proc_are_still_not_links() {
    let mut rig = Rig::new();
    let other = rig.cstr(b"/proc/self/cwd");
    let readme = rig.cstr(b"/README.md");
    let out = rig.put(&[0; 64]);
    let mut s = rig.sentry();
    assert_eq!(readlink(&mut s, other, out, 64), -errno::ENOENT);
    assert_eq!(readlink(&mut s, readme, out, 64), -errno::EINVAL);
}

#[test]
fn getrusage_gives_zeros_and_checks_its_arguments() {
    let mut rig = Rig::new();
    let out = rig.put(&[0xAA; RUSAGE_SIZE + 8]);
    let mut s = rig.sentry();
    for who in [RUSAGE_SELF, RUSAGE_CHILDREN, RUSAGE_THREAD] {
        s.memory_mut()
            .bytes_mut(out, RUSAGE_SIZE + 8)
            .unwrap()
            .fill(0xAA);
        assert_eq!(ret(&mut s, nr::GETRUSAGE, [who, out, 0, 0, 0, 0]), 0);
        let b = s.memory().bytes(out, RUSAGE_SIZE + 8).unwrap();
        assert!(b[..RUSAGE_SIZE].iter().all(|&x| x == 0), "who {who}");
        assert!(
            b[RUSAGE_SIZE..].iter().all(|&x| x == 0xAA),
            "nothing past the struct"
        );
    }
    assert_eq!(
        ret(&mut s, nr::GETRUSAGE, [2, out, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::GETRUSAGE, [RUSAGE_SELF, 0x10, 0, 0, 0, 0]),
        -errno::EFAULT
    );
}

#[test]
fn a_hard_link_is_a_copy_and_a_missing_file_is_enoent() {
    let mut rig = Rig::new();
    let data = rig.put(b"abc");
    let buf = rig.put(&[0; 8]);
    let (old, new) = (rig.cstr(b"/a"), rig.cstr(b"/b"));
    let (missing, other) = (rig.cstr(b"/none"), rig.cstr(b"/c"));
    let mut s = rig.sentry();
    write_file(&mut s, old, data, 3, 0o644);
    let link = |s: &mut S<'_>, from: u64, to: u64| {
        ret(s, nr::LINKAT, [AT_FDCWD, from, AT_FDCWD, to, 0, 0])
    };
    assert_eq!(link(&mut s, old, new), 0);
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, new, O_RDONLY, 0, 0, 0]);
    assert!(fd >= 3, "the new name is there: {fd}");
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, buf, 8, 0, 0, 0]), 3);
    assert_eq!(s.memory().bytes(buf, 3).unwrap(), b"abc");
    assert_eq!(link(&mut s, missing, other), -errno::ENOENT);
    // The new name was not made.
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, other, O_RDONLY, 0, 0, 0]),
        -errno::ENOENT
    );
}

#[test]
fn fchown_accepts_the_owner_every_file_has_and_refuses_another() {
    let mut rig = Rig::new();
    let data = rig.put(b"abc");
    let (file, missing) = (rig.cstr(b"/a"), rig.cstr(b"/none"));
    let mut s = rig.sentry();
    write_file(&mut s, file, data, 3, 0o644);
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, file, O_RDONLY, 0, 0, 0]) as u64;
    let chown = |s: &mut S<'_>, uid, gid| ret(s, nr::FCHOWN, [fd, uid, gid, 0, 0, 0]);
    assert_eq!(chown(&mut s, 0, 0), 0);
    assert_eq!(chown(&mut s, NO_CHANGE, NO_CHANGE), 0);
    assert_eq!(chown(&mut s, 0, NO_CHANGE), 0);
    assert_eq!(chown(&mut s, 1000, 0), -EPERM);
    assert_eq!(chown(&mut s, 0, 1000), -EPERM);
    assert_eq!(ret(&mut s, nr::FCHOWN, [99, 0, 0, 0, 0, 0]), -errno::EBADF);
    let at = |s: &mut S<'_>, path, uid, gid| ret(s, nr::FCHOWNAT, [AT_FDCWD, path, uid, gid, 0, 0]);
    assert_eq!(at(&mut s, file, 0, 0), 0);
    assert_eq!(at(&mut s, file, 5, 0), -EPERM);
    assert_eq!(at(&mut s, missing, 0, 0), -errno::ENOENT);
}
