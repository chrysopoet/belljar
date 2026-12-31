//! What the tests of `execve` and of processes share: a world with a carboy image and layer in
//! memory, ELF files made to measure, and readers of the program's memory.

#![allow(dead_code)]

use std::sync::atomic::AtomicU64;

use poet_vm_image::layer::{Capacity, Layer, LayerLayout};
use poet_vm_image::{DEFAULT_MISSES, Image, ReadSet};
use poet_vm_linux::heap::Heap;
use poet_vm_linux::{
    Clock, ExecStart, LayerZone, MAX_PROCS, Memory, PIPE_SIZE, PIPES, Sentry, SliceMemory, Step, nr,
};
use poet_vm_testkit::image::FakeTree;

/// The program's memory: segments and the break, the window, the free block, the stack.
pub const PROGRAM_BASE: u64 = 0x4020_0000;
pub const BRK_LIMIT: u64 = 0x40A0_0000;
pub const WINDOW: (u64, u64) = (0x40A0_0000, 0x40C0_0000);
pub const GAP: u64 = 0x40C0_0000;
pub const STACK: (u64, u64) = (0x40E0_0000, 0x4120_0000);
pub const PROGRAM_SIZE: usize = (STACK.1 - PROGRAM_BASE) as usize;
pub const IMAGE_BASE: u64 = 0x8000_0000;
pub const AT_FDCWD: u64 = (-100i64) as u64;
pub const O_RDONLY: u64 = 0;
pub const O_WRONLY: u64 = 1;
pub const O_CREAT: u64 = 0o100;
pub const O_CLOEXEC: u64 = 0o2000000;
pub const F_DUPFD_CLOEXEC: u64 = 1030;
pub const F_GETFD: u64 = 1;
pub const F_SETFD: u64 = 2;
pub const AT_EXECFN: u64 = 31;
pub const AT_BASE: u64 = 7;
pub const AT_RANDOM: u64 = 25;

pub fn capacity() -> Capacity {
    Capacity {
        entries: 256,
        path_bytes: 1 << 14,
        extents: 256,
        data_pages: 1024,
    }
}

/// An aarch64 ELF of type `kind` (2 fixed, 3 movable) with one PT_LOAD at `vaddr` of `body`, from
/// offset 0x1000, `bss` more bytes zero in memory, its entry at `vaddr`, and an interpreter path.
pub fn elf(kind: u16, vaddr: u64, body: &[u8], bss: u64, interp: Option<&[u8]>) -> Vec<u8> {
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
    f[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes());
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

pub struct Rig {
    pub image: Vec<u8>,
    pub program: Vec<u8>,
    pub layer: Vec<u8>,
    pub paths: Vec<u8>,
    pub cursor: usize,
    pub bits: Vec<AtomicU64>,
    pub misses: Vec<AtomicU64>,
    pub table: Box<poet_vm_linux::Processes>,
    /// The records of the address spaces not running.
    pub heaps: Vec<Heap>,
    /// The pipes' bytes.
    pub pipes: Vec<u8>,
}

impl Rig {
    pub fn new() -> Rig {
        Rig::of(&mut FakeTree::new())
    }

    /// A rig whose image is `tree`, with `README.md` and `bin` added.
    pub fn of(tree: &mut FakeTree) -> Rig {
        tree.file(b"README.md", b"hello\n");
        tree.folder(b"bin");
        let image = poet_vm_testkit::image::image_of(tree, 1);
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
            table: Box::new(poet_vm_linux::Processes::NEW),
            heaps: (0..MAX_PROCS).map(|_| Heap::EMPTY).collect(),
            pipes: vec![0u8; PIPES * PIPE_SIZE],
        }
    }

    pub fn put(&mut self, bytes: &[u8]) -> u64 {
        let at = self.cursor;
        self.program[at..at + bytes.len()].copy_from_slice(bytes);
        self.cursor = (at + bytes.len() + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    pub fn cstr(&mut self, s: &[u8]) -> u64 {
        let mut b = s.to_vec();
        b.push(0);
        self.put(&b)
    }

    /// A NULL-ended vector of strings in the program's memory.
    pub fn vector(&mut self, items: &[&[u8]]) -> u64 {
        let mut words: Vec<u8> = Vec::new();
        for s in items {
            words.extend(self.cstr(s).to_le_bytes());
        }
        words.extend(0u64.to_le_bytes());
        self.put(&words)
    }

    pub fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_pipes(&mut self.pipes)
            .with_records(&mut self.heaps);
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
            &mut self.table,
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

impl Rig {
    /// A sentry of a sealed world: the image alone, with no layer.
    pub fn sealed(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_pipes(&mut self.pipes)
            .with_records(&mut self.heaps);
        let heap = Heap::split(0x4040_0000, BRK_LIMIT, WINDOW.0, WINDOW.1)
            .and_then(|h| h.with_floor(PROGRAM_BASE))
            .and_then(|h| h.with_stack(STACK.0, STACK.1))
            .expect("the layout");
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_heap(heap)
    }
}

pub fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        other => panic!("call {nr} gave {other:?}, not an answer"),
    }
}

/// Writes `bytes` to a new file of the layer at `path` (in the program's memory), with `mode`.
pub fn write_file(s: &mut Sentry<'_, SliceMemory<'_>>, path: u64, buf: u64, len: usize, mode: u64) {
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

pub fn exec(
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

pub fn word(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> u64 {
    u64::from_le_bytes(s.memory().bytes(at, 8).unwrap().try_into().unwrap())
}

pub fn string(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> Vec<u8> {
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
pub type StackRead = (Vec<Vec<u8>>, Vec<Vec<u8>>, Vec<(u64, u64)>);

/// The program's arguments, environment and auxiliary vector, from its stack pointer.
pub fn stack(s: &Sentry<'_, SliceMemory<'_>>, sp: u64) -> StackRead {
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

pub fn aux(pairs: &[(u64, u64)], key: u64) -> u64 {
    pairs
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
        .expect("in the auxiliary vector")
}
