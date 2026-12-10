//! `execve` (ADR 0032), against a real carboy image and layer in memory. carboy's test tree gives
//! every file mode 0644, so the programs run here are written to the layer with mode 0755 first;
//! a program run from the image is tested on the hypervisor, with an image of a real folder.

use std::sync::atomic::AtomicU64;

use belljar_linux::heap::Heap;
use belljar_linux::{Clock, ExecStart, LayerZone, Memory, Sentry, SliceMemory, Step, errno, nr};
use carboy::layer::{Capacity, Layer, LayerLayout};
use carboy::{DEFAULT_MISSES, Image, ReadSet};
use carboy_testkit::FakeTree;

/// The program's memory: segments and the break, the window, the free block, the stack.
const PROGRAM_BASE: u64 = 0x4020_0000;
const BRK_LIMIT: u64 = 0x40A0_0000;
const WINDOW: (u64, u64) = (0x40A0_0000, 0x40C0_0000);
const GAP: u64 = 0x40C0_0000;
const STACK: (u64, u64) = (0x40E0_0000, 0x4120_0000);
const PROGRAM_SIZE: usize = (STACK.1 - PROGRAM_BASE) as usize;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const O_RDONLY: u64 = 0;
const O_WRONLY: u64 = 1;
const O_CREAT: u64 = 0o100;
const O_CLOEXEC: u64 = 0o2000000;
const F_DUPFD_CLOEXEC: u64 = 1030;
const F_GETFD: u64 = 1;
const F_SETFD: u64 = 2;
const AT_EXECFN: u64 = 31;
const AT_BASE: u64 = 7;
const AT_RANDOM: u64 = 25;

fn capacity() -> Capacity {
    Capacity {
        entries: 256,
        path_bytes: 1 << 14,
        extents: 256,
        data_pages: 1024,
    }
}

/// An aarch64 ELF of type `kind` (2 fixed, 3 movable) with one PT_LOAD at `vaddr` of `body`, from
/// offset 0x1000, `bss` more bytes zero in memory, its entry at `vaddr`, and an interpreter path.
fn elf(kind: u16, vaddr: u64, body: &[u8], bss: u64, interp: Option<&[u8]>) -> Vec<u8> {
    let mut f = vec![0u8; 0x1000 + body.len()];
    f[0..4].copy_from_slice(b"\x7fELF");
    f[4] = 2;
    f[5] = 1;
    f[16..18].copy_from_slice(&kind.to_le_bytes());
    f[18..20].copy_from_slice(&183u16.to_le_bytes());
    f[24..32].copy_from_slice(&vaddr.to_le_bytes());
    f[32..40].copy_from_slice(&64u64.to_le_bytes());
    f[54..56].copy_from_slice(&56u16.to_le_bytes());
    let n: u16 = if interp.is_some() { 2 } else { 1 };
    f[56..58].copy_from_slice(&n.to_le_bytes());
    let ph = 64;
    f[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    f[ph + 8..ph + 16].copy_from_slice(&0x1000u64.to_le_bytes());
    f[ph + 16..ph + 24].copy_from_slice(&vaddr.to_le_bytes());
    f[ph + 32..ph + 40].copy_from_slice(&(body.len() as u64).to_le_bytes());
    f[ph + 40..ph + 48].copy_from_slice(&(body.len() as u64 + bss).to_le_bytes());
    if let Some(path) = interp {
        let ph = 120;
        f[ph..ph + 4].copy_from_slice(&3u32.to_le_bytes());
        f[ph + 8..ph + 16].copy_from_slice(&0x200u64.to_le_bytes());
        f[ph + 32..ph + 40].copy_from_slice(&(path.len() as u64 + 1).to_le_bytes());
        f[0x200..0x200 + path.len()].copy_from_slice(path);
    }
    f[0x1000..].copy_from_slice(body);
    f
}

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    layer: Vec<u8>,
    paths: Vec<u8>,
    cursor: usize,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
}

impl Rig {
    fn new() -> Rig {
        let mut tree = FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        tree.folder(b"bin");
        let image = carboy_testkit::image_of(&tree, 1);
        let img = Image::open(&image).expect("image");
        let number_space = img.number_space();
        let total = LayerLayout::new(capacity()).unwrap().total as usize;
        let mut layer = vec![0u8; total];
        Layer::new(&mut layer, &img, capacity(), 1024).expect("layer");
        Rig {
            image,
            program: vec![0u8; PROGRAM_SIZE],
            layer,
            paths: vec![0u8; LayerZone::PATHS_LEN],
            cursor: 0x10_0000,
            bits: (0..ReadSet::words_for(number_space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    fn put(&mut self, bytes: &[u8]) -> u64 {
        let at = self.cursor;
        self.program[at..at + bytes.len()].copy_from_slice(bytes);
        self.cursor = (at + bytes.len() + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    fn cstr(&mut self, s: &[u8]) -> u64 {
        let mut b = s.to_vec();
        b.push(0);
        self.put(&b)
    }

    /// A NULL-ended vector of strings in the program's memory.
    fn vector(&mut self, items: &[&[u8]]) -> u64 {
        let mut words: Vec<u8> = Vec::new();
        for s in items {
            words.extend(self.cstr(s).to_le_bytes());
        }
        words.extend(0u64.to_le_bytes());
        self.put(&words)
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image);
        let zone = LayerZone {
            mem: &mut self.layer,
            budget: 1024,
            paths: &mut self.paths,
        };
        let heap = Heap::split(0x4040_0000, BRK_LIMIT, WINDOW.0, WINDOW.1)
            .and_then(|h| h.with_floor(PROGRAM_BASE))
            .and_then(|h| h.with_stack(STACK.0, STACK.1))
            .expect("the layout");
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
        )
        .with_layer(zone)
        .with_heap(heap)
        .with_clock(Clock {
            epoch_ns: 1_700_000_000_000_000_000,
            start: 0,
            frequency: 24_000_000,
        })
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        other => panic!("call {nr} gave {other:?}, not an answer"),
    }
}

/// Writes `bytes` to a new file of the layer at `path` (in the program's memory), with `mode`.
fn write_file(s: &mut Sentry<'_, SliceMemory<'_>>, path: u64, buf: u64, len: usize, mode: u64) {
    let fd = ret(
        s,
        nr::OPENAT,
        [AT_FDCWD, path, O_WRONLY | O_CREAT, mode, 0, 0],
    );
    assert!(fd >= 3, "made the file: {fd}");
    assert_eq!(
        ret(s, nr::WRITE, [fd as u64, buf, len as u64, 0, 0, 0]),
        len as i64
    );
    assert_eq!(ret(s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
}

fn exec(
    s: &mut Sentry<'_, SliceMemory<'_>>,
    path: u64,
    argv: u64,
    envp: u64,
) -> Result<ExecStart, i64> {
    match s.syscall(nr::EXECVE, [path, argv, envp, 0, 0, 0]) {
        Step::Exec(start) => Ok(start),
        Step::Return(v) => Err(-v),
        other => panic!("execve gave {other:?}"),
    }
}

fn word(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> u64 {
    u64::from_le_bytes(s.memory().bytes(at, 8).unwrap().try_into().unwrap())
}

fn string(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = at;
    loop {
        let b = s.memory().bytes(i, 1).unwrap()[0];
        if b == 0 {
            return out;
        }
        out.push(b);
        i += 1;
    }
}

/// A new stack read back: its arguments, its environment and its auxiliary vector.
type StackRead = (Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<(u64, u64)>);

/// The program's arguments, environment and auxiliary vector, from its stack pointer.
fn stack(s: &Sentry<'_, SliceMemory<'_>>, sp: u64) -> StackRead {
    let argc = word(s, sp);
    let args = (0..argc)
        .map(|i| string(s, word(s, sp + 8 + i * 8)))
        .collect();
    assert_eq!(word(s, sp + 8 + argc * 8), 0, "argv ends with NULL");
    let mut at = sp + 16 + argc * 8;
    let mut env = Vec::new();
    while word(s, at) != 0 {
        env.push(string(s, word(s, at)));
        at += 8;
    }
    at += 8;
    let mut aux = Vec::new();
    while word(s, at) != 0 {
        aux.push((word(s, at), word(s, at + 8)));
        at += 16;
    }
    (args, env, aux)
}

fn aux(pairs: &[(u64, u64)], key: u64) -> u64 {
    pairs
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .expect("in the auxiliary vector")
}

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
    // A sealed world: duplicates of image files are answered there (ADR 0027).
    let image = carboy_testkit::image_of(&tree, 1);
    let img = Image::open(&image).unwrap();
    let mem = SliceMemory::new(PROGRAM_BASE, &mut rig.program, IMAGE_BASE, &image);
    let mut s = Sentry::new(img, mem, ReadSet::new(&rig.bits, &rig.misses));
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
