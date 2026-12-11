//! A process's working folder and `umask` (ADR 0042): `chdir`, `fchdir` and `getcwd`, relative
//! paths resolved from the folder through the image and through the layer, what a child
//! inherits, and the description the folder takes.

mod rig;

use belljar_linux::{Memory, Sentry, SliceMemory, Step, errno, nr};
use rig::*;

const O_DIRECTORY: u64 = 0o200000;
const FORK: u64 = 17;
const ENOTDIR: i64 = 20;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

/// What `getcwd` says: the answer and the path it wrote.
fn getcwd(s: &mut S<'_>, buf: u64) -> (i64, String) {
    let n = ret(s, nr::GETCWD, [buf, 4096, 0, 0, 0, 0]);
    if n < 0 {
        return (n, String::new());
    }
    let text = string(s, buf);
    assert_eq!(text.len() as i64 + 1, n, "the answer counts the end");
    (n, String::from_utf8(text).unwrap())
}

fn chdir(s: &mut S<'_>, path: u64) -> i64 {
    ret(s, nr::CHDIR, [path, 0, 0, 0, 0, 0])
}

fn mkdir(s: &mut S<'_>, path: u64) {
    assert_eq!(ret(s, nr::MKDIRAT, [AT_FDCWD, path, 0o755, 0, 0, 0]), 0);
}

fn open(s: &mut S<'_>, path: u64, flags: u64) -> i64 {
    ret(s, nr::OPENAT, [AT_FDCWD, path, flags, 0, 0, 0])
}

#[test]
fn the_working_folder_starts_at_the_root_and_follows_chdir() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let work = rig.cstr(b"/work");
    let bin = rig.cstr(b"/bin");
    let up = rig.cstr(b"..");
    let missing = rig.cstr(b"nothing");
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    assert_eq!(getcwd(&mut s, buf), (2, "/".to_string()));
    mkdir(&mut s, work);
    assert_eq!(chdir(&mut s, work), 0);
    assert_eq!(getcwd(&mut s, buf), (6, "/work".to_string()));
    // A folder of the image, from inside the layer's, and the way back up.
    assert_eq!(chdir(&mut s, bin), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/bin");
    assert_eq!(chdir(&mut s, up), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/");
    assert_eq!(chdir(&mut s, missing), -errno::ENOENT);
    assert_eq!(chdir(&mut s, readme), -ENOTDIR);
    assert_eq!(chdir(&mut s, 0x10), -errno::EFAULT);
    assert_eq!(
        getcwd(&mut s, buf).1,
        "/",
        "a refused chdir changes nothing"
    );
}

#[test]
fn getcwd_checks_its_buffer() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let work = rig.cstr(b"/work");
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::GETCWD, [buf, 1, 0, 0, 0, 0]),
        -errno::ERANGE
    );
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 2, 0, 0, 0, 0]), 2);
    mkdir(&mut s, work);
    assert_eq!(chdir(&mut s, work), 0);
    assert_eq!(
        ret(&mut s, nr::GETCWD, [buf, 5, 0, 0, 0, 0]),
        -errno::ERANGE
    );
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 6, 0, 0, 0, 0]), 6);
    assert_eq!(
        ret(&mut s, nr::GETCWD, [0x10, 64, 0, 0, 0, 0]),
        -errno::EFAULT
    );
}

#[test]
fn a_relative_path_is_resolved_from_the_working_folder() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let data = rig.put(b"data");
    let work = rig.cstr(b"/work");
    let abs = rig.cstr(b"/work/a");
    let rel = rig.cstr(b"a");
    let made = rig.cstr(b"b");
    let made_abs = rig.cstr(b"/work/b");
    let readme = rig.cstr(b"README.md");
    let root = rig.cstr(b"/");
    let mut s = rig.sentry();
    mkdir(&mut s, work);
    write_file(&mut s, abs, data, 4, 0o644);
    assert_eq!(chdir(&mut s, work), 0);
    let fd = open(&mut s, rel, O_RDONLY);
    assert!(fd >= 3, "opened a/ from /work: {fd}");
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, buf, 8, 0, 0, 0]), 4);
    assert_eq!(
        open(&mut s, readme, O_RDONLY),
        -errno::ENOENT,
        "not in /work"
    );
    // A file made by a relative path is in the working folder.
    write_file(&mut s, made, data, 4, 0o644);
    assert!(open(&mut s, made_abs, O_RDONLY) >= 3);
    assert_eq!(chdir(&mut s, root), 0);
    assert!(open(&mut s, readme, O_RDONLY) >= 3, "in the root again");
}

#[test]
fn a_working_folder_of_the_image_resolves_while_the_layer_has_no_change() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let bin = rig.cstr(b"/bin");
    let st = rig.put(&[0; 128]);
    let dot = rig.cstr(b".");
    let mut s = rig.sentry();
    assert_eq!(chdir(&mut s, bin), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/bin");
    let _ = (st, dot);
    let fd = open(&mut s, dot, O_RDONLY | O_DIRECTORY);
    assert!(fd >= 3, "`.` is the working folder");
}

#[test]
fn chdir_leaves_no_descriptor_and_a_description_per_working_folder_only() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let a = rig.cstr(b"/a");
    let b = rig.cstr(b"/b");
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    mkdir(&mut s, a);
    mkdir(&mut s, b);
    // 300 changes between two folders never use more than one description at a time.
    for i in 0..300 {
        assert_eq!(chdir(&mut s, if i % 2 == 0 { a } else { b }), 0);
    }
    let _ = buf;
    // The descriptors are as they were: the next open is the lowest free one.
    let fd = open(&mut s, readme, O_RDONLY);
    assert_eq!(fd, 3);
    // Every other description is free but this one, the streams' and the working folder's:
    // FDS less 3 less 1 files open.
    let mut open_files = vec![fd];
    loop {
        let fd = open(&mut s, readme, O_RDONLY);
        if fd < 0 {
            assert_eq!(fd, -errno::EMFILE);
            break;
        }
        open_files.push(fd);
    }
    assert_eq!(open_files.len(), belljar_linux::FDS - 3 - 1);
}

#[test]
fn fchdir_takes_a_folder_descriptor_and_refuses_the_rest() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let work = rig.cstr(b"/work");
    let readme = rig.cstr(b"/README.md");
    let mut s = rig.sentry();
    mkdir(&mut s, work);
    let folder = open(&mut s, work, O_RDONLY | O_DIRECTORY);
    let file = open(&mut s, readme, O_RDONLY);
    assert_eq!(ret(&mut s, nr::FCHDIR, [40, 0, 0, 0, 0, 0]), -errno::EBADF);
    assert_eq!(
        ret(&mut s, nr::FCHDIR, [file as u64, 0, 0, 0, 0, 0]),
        -ENOTDIR
    );
    assert_eq!(ret(&mut s, nr::FCHDIR, [folder as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/work");
    // The working folder keeps its description when the descriptor closes.
    assert_eq!(ret(&mut s, nr::CLOSE, [folder as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/work");
}

#[test]
fn a_fork_child_has_its_parents_working_folder_and_umask_and_changes_its_own() {
    let mut rig = Rig::new();
    let buf = rig.put(&[0; 64]);
    let work = rig.cstr(b"/work");
    let other = rig.cstr(b"/other");
    let mut s = rig.sentry();
    mkdir(&mut s, work);
    mkdir(&mut s, other);
    assert_eq!(chdir(&mut s, work), 0);
    assert_eq!(ret(&mut s, nr::UMASK, [0o077, 0, 0, 0, 0, 0]), 0o022);
    s.on_thread(0);
    let Step::Start(child) = s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]) else {
        panic!("a fork");
    };
    s.on_thread(child.slot);
    assert_eq!(getcwd(&mut s, buf).1, "/work");
    assert_eq!(ret(&mut s, nr::UMASK, [0o002, 0, 0, 0, 0, 0]), 0o077);
    assert_eq!(chdir(&mut s, other), 0);
    assert_eq!(getcwd(&mut s, buf).1, "/other");
    // The parent keeps its own, whichever of them runs.
    s.on_thread(0);
    assert_eq!(getcwd(&mut s, buf).1, "/work");
    assert_eq!(ret(&mut s, nr::UMASK, [0o077, 0, 0, 0, 0, 0]), 0o077);
    s.on_thread(child.slot);
    assert_eq!(getcwd(&mut s, buf).1, "/other");
    assert_eq!(ret(&mut s, nr::UMASK, [0o002, 0, 0, 0, 0, 0]), 0o002);
}

#[test]
fn a_process_that_ends_gives_back_its_working_folder() {
    let mut rig = Rig::new();
    let work = rig.cstr(b"/work");
    let readme = rig.cstr(b"/README.md");
    let status = rig.put(&[0; 4]);
    let mut s = rig.sentry();
    mkdir(&mut s, work);
    // 100 children in turn each take a working folder and end; the parent keeps the root, so the
    // descriptions all come back.
    for _ in 0..100 {
        // The memory here is one slice for every space, which a child's end clears where it held
        // blocks; a real child's are copies. So the paths are written again each time.
        s.on_thread(0);
        s.memory_mut()
            .bytes_mut(work, 6)
            .unwrap()
            .copy_from_slice(b"/work\0");
        s.memory_mut()
            .bytes_mut(readme, 11)
            .unwrap()
            .copy_from_slice(b"/README.md\0");
        let Step::Start(child) = s.syscall(nr::CLONE, [FORK, 0, 0, 0, 0, 0]) else {
            panic!("a fork");
        };
        s.on_thread(child.slot);
        assert_eq!(chdir(&mut s, work), 0);
        assert!(matches!(
            s.syscall(nr::EXIT_GROUP, [0; 6]),
            Step::ExitProcess(_)
        ));
        s.on_thread(0);
        assert_eq!(
            ret(&mut s, nr::WAIT4, [u64::MAX, status, 0, 0, 0, 0]),
            child.tid
        );
    }
    s.memory_mut()
        .bytes_mut(readme, 11)
        .unwrap()
        .copy_from_slice(b"/README.md\0");
    let mut open_files = 0;
    while open(&mut s, readme, O_RDONLY) >= 0 {
        open_files += 1;
    }
    assert_eq!(
        open_files,
        belljar_linux::FDS - 3,
        "no description is kept by a child that ended"
    );
}

#[test]
fn umask_returns_the_old_mask_keeps_nine_bits_and_shapes_new_modes() {
    let mut rig = Rig::new();
    let data = rig.put(b"data");
    let one = rig.cstr(b"/one");
    let two = rig.cstr(b"/two");
    let dir = rig.cstr(b"/dir");
    let st = rig.put(&[0; 128]);
    let mut s = rig.sentry();
    let mode_of = |s: &mut S<'_>, path: u64| {
        assert_eq!(ret(s, nr::NEWFSTATAT, [AT_FDCWD, path, st, 0, 0, 0]), 0);
        u32::from_le_bytes(s.memory().bytes(st + 16, 4).unwrap().try_into().unwrap()) & 0o7777
    };
    assert_eq!(ret(&mut s, nr::UMASK, [0o077, 0, 0, 0, 0, 0]), 0o022);
    write_file(&mut s, one, data, 4, 0o666);
    assert_eq!(mode_of(&mut s, one), 0o600);
    assert_eq!(ret(&mut s, nr::UMASK, [0, 0, 0, 0, 0, 0]), 0o077);
    write_file(&mut s, two, data, 4, 0o666);
    assert_eq!(mode_of(&mut s, two), 0o666);
    // Only the nine permission bits are kept.
    assert_eq!(ret(&mut s, nr::UMASK, [0o17022, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::UMASK, [0o022, 0, 0, 0, 0, 0]), 0o022);
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o777, 0, 0, 0]), 0);
    assert_eq!(mode_of(&mut s, dir), 0o755);
}

#[test]
fn execve_finds_a_relative_program_from_the_working_folder() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 64], 0, None);
    let buf = rig.put(&program);
    let path = rig.cstr(b"/bin/prog");
    let relative = rig.cstr(b"prog");
    let bin = rig.cstr(b"/bin");
    let argv = rig.vector(&[b"prog"]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    assert_eq!(exec(&mut s, relative, argv, 0).unwrap_err(), errno::ENOENT);
    assert_eq!(chdir(&mut s, bin), 0);
    exec(&mut s, relative, argv, 0).expect("execve of a name in the working folder");
}
