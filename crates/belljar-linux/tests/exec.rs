//! `execve`, against a real carboy image and layer in memory. carboy's test tree gives
//! every file mode 0644, so the programs run here are written to the layer with mode 0755 first;
//! a program run from the image is tested on the hypervisor, with an image of a real folder.

mod rig;

use belljar_image::{Image, ReadSet};
use belljar_linux::{Memory, Sentry, SliceMemory, Step, errno, nr};
use belljar_testkit::image::FakeTree;
use rig::*;

#[test]
fn a_program_written_to_the_layer_replaces_the_one_running() {
    let mut rig = Rig::new();
    let body: Vec<u8> = (0..0x80u8).collect();
    let program = elf(2, PROGRAM_BASE, &body, 0x1000, None);
    let (buf, path) = (rig.put(&program), rig.cstr(b"/bin/prog"));
    let argv = rig.vector(&[b"prog", b"one", b"two"]);
    let envp = rig.vector(&[b"HOME=/root", b"LANG=C"]);
    let readme = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    // Memory the old program had, which must not be seen by the new one.
    let old = ret(&mut s, nr::MMAP, [0, 4096, 3, 0x22, u64::MAX, 0]) as u64;
    s.memory_mut()
        .bytes_mut(old, 4)
        .unwrap()
        .copy_from_slice(b"OLD!");
    let kept = ret(&mut s, nr::OPENAT, [AT_FDCWD, readme, O_RDONLY, 0, 0, 0]);
    let closed = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, readme, O_RDONLY | O_CLOEXEC, 0, 0, 0],
    );

    let start = exec(&mut s, path, argv, envp).expect("execve");
    assert_eq!(start.entry, PROGRAM_BASE);
    assert_eq!(
        s.memory().bytes(PROGRAM_BASE, 0x80).unwrap(),
        &body[..],
        "the segment"
    );
    assert!(
        s.memory()
            .bytes(PROGRAM_BASE + 0x80, 0x1000)
            .unwrap()
            .iter()
            .all(|b| *b == 0),
        "its zero tail"
    );
    assert_eq!(
        s.memory().bytes(old, 4).unwrap(),
        &[0; 4],
        "the old mapping is gone"
    );
    assert!(!s.covers(old, 1), "and no longer mapped");
    let (args, env, pairs) = stack(&s, start.sp);
    assert_eq!(start.sp % 16, 0);
    assert!(start.sp < STACK.1 && start.sp > STACK.0);
    assert_eq!(args, [b"prog".to_vec(), b"one".to_vec(), b"two".to_vec()]);
    assert_eq!(env, [b"HOME=/root".to_vec(), b"LANG=C".to_vec()]);
    assert_eq!(string(&s, aux(&pairs, AT_EXECFN)), b"/bin/prog");
    assert_eq!(aux(&pairs, AT_RANDOM), start.random_at);
    assert_eq!(aux(&pairs, AT_BASE), 0, "no interpreter");
    // The break starts again on the 2 MiB boundary above the program.
    assert_eq!(ret(&mut s, nr::BRK, [0, 0, 0, 0, 0, 0]), 0x4040_0000);
    // Close-on-exec descriptors are closed; the others are kept.
    assert_eq!(
        ret(&mut s, nr::FCNTL, [kept as u64, F_GETFD, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [closed as u64, F_GETFD, 0, 0, 0, 0]),
        -errno::EBADF
    );
}

#[test]
fn a_dynamic_program_gets_its_interpreter_from_the_layer() {
    let mut rig = Rig::new();
    let program = elf(3, 0, &[1; 64], 0, Some(b"/bin/ld.so"));
    let loader = elf(3, 0x100, &[2; 64], 0, None);
    let (pbuf, ppath) = (rig.put(&program), rig.cstr(b"/bin/dyn"));
    let (lbuf, lpath) = (rig.put(&loader), rig.cstr(b"/bin/ld.so"));
    let argv = rig.vector(&[b"dyn"]);
    let mut s = rig.sentry();
    write_file(&mut s, ppath, pbuf, program.len(), 0o755);
    assert_eq!(
        exec(&mut s, ppath, argv, 0),
        Err(errno::ENOENT),
        "no interpreter yet"
    );
    write_file(&mut s, lpath, lbuf, loader.len(), 0o755);
    let start = exec(&mut s, ppath, argv, 0).expect("execve");
    let base = PROGRAM_BASE + (2 << 20);
    assert_eq!(start.entry, base + 0x100, "it starts in the interpreter");
    assert_eq!(s.memory().bytes(PROGRAM_BASE, 64).unwrap(), &[1; 64]);
    assert_eq!(s.memory().bytes(base + 0x100, 64).unwrap(), &[2; 64]);
    let (_, env, pairs) = stack(&s, start.sp);
    assert!(env.is_empty(), "a NULL environment is empty");
    assert_eq!(aux(&pairs, AT_BASE), base);
}

/// A program whose `PT_INTERP` lies past its first 4 KiB, as a linker that appends a segment
/// leaves it (python-build-standalone's CPython has it 70 MB in): Linux reads the path there, and so
/// does belljar. Before, it was `ENOEXEC`.
#[test]
fn a_dynamic_program_whose_interpreter_path_is_past_its_head_runs() {
    let mut rig = Rig::new();
    let mut program = elf(3, 0, &[1; 64], 0, Some(b"/bin/ld.so"));
    let far = program.len() as u64 + 0x2000;
    program[120 + 8..120 + 16].copy_from_slice(&far.to_le_bytes());
    program[0x200..0x200 + 10].fill(0);
    program.resize(far as usize, 0);
    program.extend_from_slice(b"/bin/ld.so\0");
    let loader = elf(3, 0x100, &[2; 64], 0, None);
    let (pbuf, ppath) = (rig.put(&program), rig.cstr(b"/bin/dyn"));
    let (lbuf, lpath) = (rig.put(&loader), rig.cstr(b"/bin/ld.so"));
    let argv = rig.vector(&[b"dyn"]);
    let mut s = rig.sentry();
    write_file(&mut s, ppath, pbuf, program.len(), 0o755);
    write_file(&mut s, lpath, lbuf, loader.len(), 0o755);
    let start = exec(&mut s, ppath, argv, 0).expect("execve");
    let base = PROGRAM_BASE + (2 << 20);
    assert_eq!(start.entry, base + 0x100, "it starts in the interpreter");
    assert_eq!(s.memory().bytes(base + 0x100, 64).unwrap(), &[2; 64]);
}

/// The path read from past the head is checked as one in it is: a NUL inside it is `ENOEXEC`.
#[test]
fn a_damaged_interpreter_path_past_the_head_is_enoexec() {
    let mut rig = Rig::new();
    let mut program = elf(3, 0, &[1; 64], 0, Some(b"/bin/ld.so"));
    let far = program.len() as u64 + 0x2000;
    program[120 + 8..120 + 16].copy_from_slice(&far.to_le_bytes());
    program.resize(far as usize, 0);
    program.extend_from_slice(b"/bin\0d.so\0");
    let (pbuf, ppath) = (rig.put(&program), rig.cstr(b"/bin/dyn"));
    let argv = rig.vector(&[b"dyn"]);
    let mut s = rig.sentry();
    write_file(&mut s, ppath, pbuf, program.len(), 0o755);
    assert_eq!(exec(&mut s, ppath, argv, 0), Err(errno::ENOEXEC));
}

#[test]
fn a_script_runs_through_its_interpreter_with_linuxs_arguments() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 16], 0, None);
    let (buf, prog) = (rig.put(&program), rig.cstr(b"/bin/prog"));
    let first = b"#!/bin/inner  -x  y \nignored\n";
    let inner = b"#! /bin/prog -q\n";
    let (fbuf, fpath) = (rig.put(first), rig.cstr(b"/bin/outer"));
    let (ibuf, ipath) = (rig.put(inner), rig.cstr(b"/bin/inner"));
    let argv = rig.vector(&[b"outer", b"arg1"]);
    let mut s = rig.sentry();
    write_file(&mut s, prog, buf, program.len(), 0o755);
    write_file(&mut s, fpath, fbuf, first.len(), 0o755);
    write_file(&mut s, ipath, ibuf, inner.len(), 0o755);
    let start = exec(&mut s, fpath, argv, 0).expect("execve");
    let (args, _, pairs) = stack(&s, start.sp);
    // outer names inner with the one argument "-x  y"; inner names prog with "-q". Each step puts
    // the interpreter, its argument and the file's path before what followed the first word.
    let want: Vec<&[u8]> = vec![
        b"/bin/prog",
        b"-q",
        b"/bin/inner",
        b"-x  y",
        b"/bin/outer",
        b"arg1",
    ];
    assert_eq!(args, want);
    assert_eq!(
        string(&s, aux(&pairs, AT_EXECFN)),
        b"/bin/outer",
        "the path given"
    );
}

#[test]
fn a_chain_of_five_scripts_is_a_loop() {
    let mut rig = Rig::new();
    let script = b"#!/bin/self\n";
    let (buf, path) = (rig.put(script), rig.cstr(b"/bin/self"));
    let argv = rig.vector(&[b"self"]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, script.len(), 0o755);
    assert_eq!(exec(&mut s, path, argv, 0), Err(errno::ELOOP));
}

#[test]
fn every_refusal_leaves_the_old_program_as_it_was() {
    let mut rig = Rig::new();
    let junk = b"not a program at all";
    let (jbuf, jpath) = (rig.put(junk), rig.cstr(b"/bin/junk"));
    let program = elf(2, PROGRAM_BASE, &[7; 16], 0, None);
    let (pbuf, ppath) = (rig.put(&program), rig.cstr(b"/bin/prog"));
    let far = elf(2, 0x7000_0000, &[7; 16], 0, None);
    let (fbuf, fpath) = (rig.put(&far), rig.cstr(b"/bin/far"));
    let (missing, folder, readme) = (
        rig.cstr(b"/bin/none"),
        rig.cstr(b"/bin"),
        rig.cstr(b"/README.md"),
    );
    let empty = rig.cstr(b"");
    let huge = vec![b'a'; 200 << 10];
    let argv = rig.vector(&[b"x"]);
    let big_argv = rig.vector(&[&huge]);
    let marker = rig.put(b"still here");
    let mut s = rig.sentry();
    write_file(&mut s, jpath, jbuf, junk.len(), 0o755);
    write_file(&mut s, ppath, pbuf, program.len(), 0o644);
    write_file(&mut s, fpath, fbuf, far.len(), 0o755);
    assert_eq!(exec(&mut s, missing, argv, 0), Err(errno::ENOENT));
    assert_eq!(exec(&mut s, empty, argv, 0), Err(errno::ENOENT));
    assert_eq!(exec(&mut s, folder, argv, 0), Err(errno::EACCES));
    assert_eq!(
        exec(&mut s, readme, argv, 0),
        Err(errno::EACCES),
        "an image file of mode 0644"
    );
    assert_eq!(
        exec(&mut s, ppath, argv, 0),
        Err(errno::EACCES),
        "no execute bit"
    );
    assert_eq!(exec(&mut s, jpath, argv, 0), Err(errno::ENOEXEC));
    assert_eq!(
        exec(&mut s, fpath, argv, 0),
        Err(errno::ENOEXEC),
        "outside the program's memory"
    );
    assert_eq!(
        exec(&mut s, jpath, big_argv, 0),
        Err(errno::E2BIG),
        "an argument over 128 KiB"
    );
    assert_eq!(exec(&mut s, 8, argv, 0), Err(errno::EFAULT));
    assert_eq!(
        s.syscall(nr::EXECVEAT, [AT_FDCWD, jpath, argv, 0, 0x1000, 0]),
        Step::Return(-errno::ENOSYS),
        "AT_EMPTY_PATH"
    );
    assert_eq!(
        s.syscall(nr::EXECVEAT, [AT_FDCWD, jpath, argv, 0, 0x8, 0]),
        Step::Return(-errno::EINVAL)
    );
    assert_eq!(s.memory().bytes(marker, 10).unwrap(), b"still here");
    assert_eq!(
        s.memory().bytes(GAP, 64).unwrap(),
        &[0; 64],
        "the staging block was given back"
    );
}

#[test]
fn a_process_with_threads_cannot_execve_yet() {
    let mut rig = Rig::new();
    let program = elf(2, PROGRAM_BASE, &[7; 16], 0, None);
    let (buf, path) = (rig.put(&program), rig.cstr(b"/bin/prog"));
    let argv = rig.vector(&[b"prog"]);
    let mut s = rig.sentry();
    write_file(&mut s, path, buf, program.len(), 0o755);
    let flags = belljar_linux::thread::THREAD_FLAGS;
    assert!(matches!(
        s.syscall(nr::CLONE, [flags, STACK.0 + 4096, 0, 0, 0, 0]),
        Step::Start(_)
    ));
    assert_eq!(exec(&mut s, path, argv, 0), Err(errno::EAGAIN));
}

#[test]
fn the_close_on_exec_mark_is_kept_set_and_cleared() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"README.md");
    let mut s = rig.sentry();
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, readme, O_RDONLY, 0, 0, 0]) as u64;
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_SETFD, 1, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_SETFD, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]), 0);
    let cloexec = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, readme, O_RDONLY | O_CLOEXEC, 0, 0, 0],
    ) as u64;
    assert_eq!(ret(&mut s, nr::FCNTL, [cloexec, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::CLOSE, [cloexec, 0, 0, 0, 0, 0]), 0);
    let reused = ret(&mut s, nr::OPENAT, [AT_FDCWD, readme, O_RDONLY, 0, 0, 0]) as u64;
    assert_eq!(reused, cloexec, "the lowest free descriptor");
    assert_eq!(
        ret(&mut s, nr::FCNTL, [reused, F_GETFD, 0, 0, 0, 0]),
        0,
        "a new descriptor is not marked"
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [1, F_GETFD, 0, 0, 0, 0]),
        0,
        "the streams are never marked"
    );
}

#[test]
fn a_duplicate_takes_the_mark_its_call_asks_for() {
    let mut rig = Rig::new();
    let readme = rig.cstr(b"README.md");
    let mut tree = FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    // A sealed world: duplicates of image files are answered there.
    let image = belljar_testkit::image::image_of(&tree, 1);
    let img = Image::open(&image).unwrap();
    let mem = SliceMemory::new(PROGRAM_BASE, &mut rig.program, IMAGE_BASE, &image);
    let mut s = Sentry::new(
        img,
        mem,
        ReadSet::new(&rig.bits, &rig.misses),
        &mut rig.table,
    );
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, readme, O_RDONLY | O_CLOEXEC, 0, 0, 0],
    ) as u64;
    let dup = ret(&mut s, nr::FCNTL, [fd, 0, 0, 0, 0, 0]) as u64;
    assert_eq!(
        ret(&mut s, nr::FCNTL, [dup, F_GETFD, 0, 0, 0, 0]),
        0,
        "F_DUPFD clears it"
    );
    let dup = ret(&mut s, nr::FCNTL, [fd, F_DUPFD_CLOEXEC, 0, 0, 0, 0]) as u64;
    assert_eq!(
        ret(&mut s, nr::FCNTL, [dup, F_GETFD, 0, 0, 0, 0]),
        1,
        "F_DUPFD_CLOEXEC sets it"
    );
}
