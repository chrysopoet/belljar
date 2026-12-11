//! Open-file descriptions, the standard streams among them, and pipes (ADR 0033), decided against
//! a fake program memory with the pipes' buffers.

use std::sync::atomic::AtomicU64;

use belljar_linux::{
    Clock, LayerZone, PIPE_SIZE, PIPES, SLICE_WAIT_WORDS, Sentry, SliceMemory, Step, Wait, Wake,
    errno, nr,
};
use carboy::layer::{Capacity, Layer, LayerLayout};
use carboy::{DEFAULT_MISSES, Image, ReadSet};
use carboy_testkit::FakeTree;

const PROGRAM_BASE: u64 = 0x4020_0000;
const PROGRAM_SIZE: usize = 1 << 20;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const O_RDONLY: u64 = 0;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0o100;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const F_DUPFD: u64 = 0;
const F_GETFD: u64 = 1;
const F_GETFL: u64 = 3;
const F_SETFL: u64 = 4;
const F_SETPIPE_SZ: u64 = 1031;
const F_GETPIPE_SZ: u64 = 1032;
const FIONREAD: u64 = 0x541B;
const SEEK_SET: u64 = 0;
const EPIPE: i64 = 32;
const ENFILE: i64 = 23;
const EPERM: i64 = 1;
const POLLIN: u16 = 0x1;
const POLLOUT: u16 = 0x4;
const POLLERR: u16 = 0x8;
const POLLHUP: u16 = 0x10;

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    pipes: Vec<u8>,
    layer: Vec<u8>,
    paths: Vec<u8>,
    cursor: usize,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
}

fn capacity() -> Capacity {
    Capacity {
        entries: 64,
        path_bytes: 1 << 12,
        extents: 64,
        data_pages: 64,
    }
}

impl Rig {
    fn new() -> Rig {
        let mut t = FakeTree::new();
        t.file(b"README.md", b"0123456789");
        let image = carboy_testkit::image_of(&t, 1);
        let img = Image::open(&image).expect("image");
        let space = img.number_space();
        let mut layer = vec![0u8; LayerLayout::new(capacity()).unwrap().total as usize];
        Layer::new(&mut layer, &img, capacity(), 1 << 20).expect("layer");
        Rig {
            image,
            program: vec![0; PROGRAM_SIZE],
            pipes: vec![0; PIPES * PIPE_SIZE],
            layer,
            paths: vec![0; LayerZone::PATHS_LEN],
            cursor: 0x100,
            bits: (0..ReadSet::words_for(space).max(1))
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

    fn cstr(&mut self, s: &str) -> u64 {
        self.put(&[s.as_bytes(), b"\0"].concat())
    }

    fn area(&mut self, len: usize) -> u64 {
        let at = self.cursor;
        self.cursor = (at + len + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    /// A sealed world with the pipes' buffers.
    fn sealed(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_pipes(&mut self.pipes);
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
        )
    }

    /// A world with a layer and the pipes' buffers.
    fn layered(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_pipes(&mut self.pipes);
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
        )
        .with_layer(LayerZone {
            mem: &mut self.layer,
            budget: 1 << 20,
            paths: &mut self.paths,
        })
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        other => panic!("call {nr} gave {other:?}, not an answer"),
    }
}

fn read(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, buf: u64, n: u64) -> Vec<u8> {
    let got = ret(s, nr::READ, [fd as u64, buf, n, 0, 0, 0]);
    assert!(got >= 0, "read gave {got}");
    s.memory().bytes(buf, got as usize).unwrap().to_vec()
}

/// A pipe's two descriptors.
fn pipe(s: &mut Sentry<'_, SliceMemory<'_>>, out: u64, flags: u64) -> (i64, i64) {
    assert_eq!(ret(s, nr::PIPE2, [out, flags, 0, 0, 0, 0]), 0);
    let b = s.memory().bytes(out, 8).unwrap();
    (
        i64::from(i32::from_le_bytes(b[..4].try_into().unwrap())),
        i64::from(i32::from_le_bytes(b[4..].try_into().unwrap())),
    )
}

use belljar_linux::Memory;

#[test]
fn duplicates_share_the_offset_and_the_status_flags() {
    let mut rig = Rig::new();
    let path = rig.cstr("/README.md");
    let buf = rig.area(64);
    let mut s = rig.sealed();
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, path, O_RDONLY, 0, 0, 0]);
    assert_eq!(fd, 3);
    let dup = ret(&mut s, nr::DUP, [fd as u64, 0, 0, 0, 0, 0]);
    assert_eq!(dup, 4);
    assert_eq!(read(&mut s, fd, buf, 3), b"012");
    assert_eq!(read(&mut s, dup, buf, 3), b"345", "the duplicate goes on");
    assert_eq!(
        ret(&mut s, nr::LSEEK, [dup as u64, 1, SEEK_SET, 0, 0, 0]),
        1
    );
    assert_eq!(read(&mut s, fd, buf, 2), b"12", "a seek moves both");
    let far = ret(&mut s, nr::FCNTL, [fd as u64, F_DUPFD, 10, 0, 0, 0]);
    assert_eq!(far, 10);
    assert_eq!(
        ret(
            &mut s,
            nr::FCNTL,
            [far as u64, F_SETFL, O_NONBLOCK, 0, 0, 0]
        ),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [fd as u64, F_GETFL, 0, 0, 0, 0]) as u64 & O_NONBLOCK,
        O_NONBLOCK,
        "a status flag is the description's"
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        read(&mut s, dup, buf, 2),
        b"34",
        "the description outlives one name"
    );
    assert_eq!(
        ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]),
        -errno::EBADF
    );
}

#[test]
fn a_layer_file_and_a_device_are_duplicated_too() {
    let mut rig = Rig::new();
    let path = rig.cstr("/new.txt");
    let null = rig.cstr("/dev/null");
    let text = rig.put(b"abcdef");
    let buf = rig.area(64);
    let mut s = rig.layered();
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    let dup = ret(&mut s, nr::FCNTL, [fd as u64, F_DUPFD, 0, 0, 0, 0]);
    assert!(dup > fd, "{dup}");
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, text, 3, 0, 0, 0]), 3);
    assert_eq!(
        ret(&mut s, nr::WRITE, [dup as u64, text + 3, 3, 0, 0, 0]),
        3
    );
    assert_eq!(ret(&mut s, nr::LSEEK, [fd as u64, 0, SEEK_SET, 0, 0, 0]), 0);
    assert_eq!(read(&mut s, dup, buf, 64), b"abcdef", "one offset for both");
    let dev = ret(&mut s, nr::OPENAT, [AT_FDCWD, null, O_RDWR, 0, 0, 0]);
    let dev_dup = ret(&mut s, nr::DUP, [dev as u64, 0, 0, 0, 0, 0]);
    assert_eq!(
        ret(&mut s, nr::WRITE, [dev_dup as u64, text, 6, 0, 0, 0]),
        6
    );
}

#[test]
fn dup3_follows_linux() {
    let mut rig = Rig::new();
    let path = rig.cstr("/README.md");
    let buf = rig.area(64);
    let mut s = rig.sealed();
    let a = ret(&mut s, nr::OPENAT, [AT_FDCWD, path, O_RDONLY, 0, 0, 0]);
    let b = ret(&mut s, nr::OPENAT, [AT_FDCWD, path, O_RDONLY, 0, 0, 0]);
    assert_eq!(read(&mut s, b, buf, 4), b"0123");
    assert_eq!(
        ret(&mut s, nr::DUP3, [a as u64, b as u64, 1, 0, 0, 0]),
        -errno::EINVAL,
        "flags"
    );
    assert_eq!(
        ret(&mut s, nr::DUP3, [a as u64, a as u64, 0, 0, 0, 0]),
        -errno::EINVAL,
        "itself"
    );
    assert_eq!(
        ret(&mut s, nr::DUP3, [a as u64, 64, 0, 0, 0, 0]),
        -errno::EBADF,
        "out of range"
    );
    assert_eq!(
        ret(&mut s, nr::DUP3, [40, 41, 0, 0, 0, 0]),
        -errno::EBADF,
        "not open"
    );
    assert_eq!(
        ret(&mut s, nr::DUP3, [a as u64, b as u64, O_CLOEXEC, 0, 0, 0]),
        b
    );
    assert_eq!(
        read(&mut s, b, buf, 4),
        b"0123",
        "b now names a's description"
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [b as u64, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::FCNTL, [a as u64, F_GETFD, 0, 0, 0, 0]), 0);
    assert_eq!(read(&mut s, a, buf, 2), b"45");
    assert_eq!(ret(&mut s, nr::DUP3, [a as u64, 30, 0, 0, 0, 0]), 30);
    assert_eq!(ret(&mut s, nr::DUP, [99, 0, 0, 0, 0, 0]), -errno::EBADF);
}

#[test]
fn the_standard_streams_close_and_take_another_file() {
    let mut rig = Rig::new();
    let path = rig.cstr("/out.txt");
    let text = rig.put(b"to the file\n");
    let buf = rig.area(64);
    let mut s = rig.layered();
    // A write to any descriptor of a stream goes to the host with the stream's number.
    let copy = ret(&mut s, nr::DUP, [2, 0, 0, 0, 0, 0]);
    assert_eq!(copy, 3);
    assert_eq!(
        s.syscall(nr::WRITE, [copy as u64, text, 4, 0, 0, 0]),
        Step::Forward {
            nr: nr::WRITE,
            args: [2, text, 4, 0, 0, 0]
        }
    );
    assert_eq!(
        ret(&mut s, nr::WRITE, [0, text, 4, 0, 0, 0]),
        -errno::EBADF,
        "the input"
    );
    assert_eq!(
        ret(&mut s, nr::READ, [0, buf, 4, 0, 0, 0]),
        0,
        "the input is at its end"
    );
    // Closing 1 frees it; the next descriptor takes it; writes to 1 reach the file.
    assert_eq!(ret(&mut s, nr::CLOSE, [1, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [1, text, 4, 0, 0, 0]), -errno::EBADF);
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert_eq!(fd, 1, "the lowest free descriptor");
    assert_eq!(ret(&mut s, nr::WRITE, [1, text, 12, 0, 0, 0]), 12);
    assert_eq!(ret(&mut s, nr::LSEEK, [1, 0, SEEK_SET, 0, 0, 0]), 0);
    assert_eq!(read(&mut s, 1, buf, 64), b"to the file\n");
    // And back to the host's output, from the copy of 2... of its stream: `dup2(copy, 1)`.
    assert_eq!(ret(&mut s, nr::DUP3, [copy as u64, 1, 0, 0, 0, 0]), 1);
    assert_eq!(
        s.syscall(nr::WRITE, [1, text, 4, 0, 0, 0]),
        Step::Forward {
            nr: nr::WRITE,
            args: [2, text, 4, 0, 0, 0]
        }
    );
}

#[test]
fn a_pipe_carries_bytes_and_ends_as_linux_says() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"hello");
    let buf = rig.area(64);
    let stat = rig.area(128);
    let rig_act = rig.area(32);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    assert_eq!((r, w), (3, 4));
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 5, 0, 0, 0]), 5);
    assert_eq!(
        ret(&mut s, nr::IOCTL, [r as u64, FIONREAD, buf, 0, 0, 0]),
        0
    );
    assert_eq!(s.memory().bytes(buf, 4).unwrap(), 5u32.to_le_bytes());
    assert_eq!(read(&mut s, r, buf, 3), b"hel");
    assert_eq!(read(&mut s, r, buf, 64), b"lo");
    assert_eq!(
        ret(&mut s, nr::READ, [w as u64, buf, 1, 0, 0, 0]),
        -errno::EBADF
    );
    assert_eq!(
        ret(&mut s, nr::WRITE, [r as u64, text, 1, 0, 0, 0]),
        -errno::EBADF
    );
    assert_eq!(
        ret(&mut s, nr::LSEEK, [r as u64, 0, SEEK_SET, 0, 0, 0]),
        -errno::ESPIPE
    );
    assert_eq!(ret(&mut s, nr::FSTAT, [r as u64, stat, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(stat + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode, 0o010600, "a FIFO");
    assert_eq!(ret(&mut s, nr::FCNTL, [w as u64, F_GETFL, 0, 0, 0, 0]), 1);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [r as u64, F_GETPIPE_SZ, 0, 0, 0, 0]),
        65536
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [r as u64, F_SETPIPE_SZ, 4096, 0, 0, 0]),
        65536
    );
    assert_eq!(
        ret(
            &mut s,
            nr::FCNTL,
            [r as u64, F_SETPIPE_SZ, 1 << 20, 0, 0, 0]
        ),
        -EPERM
    );
    // The write end's last descriptor closes: the read end is at its end.
    let w2 = ret(&mut s, nr::DUP, [w as u64, 0, 0, 0, 0, 0]);
    assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::WRITE, [w2 as u64, text, 2, 0, 0, 0]),
        2,
        "one name remains"
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [w2 as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(read(&mut s, r, buf, 64), b"he");
    assert_eq!(
        ret(&mut s, nr::READ, [r as u64, buf, 64, 0, 0, 0]),
        0,
        "no writer: the end"
    );
    // With no reader, a write is EPIPE, once SIGPIPE is ignored as Rust and most programs do
    // (ADR 0039: its default ends the process).
    let mut ignore = [0u8; 32];
    ignore[0] = 1;
    let act = rig_act;
    s.memory_mut()
        .bytes_mut(act, 32)
        .unwrap()
        .copy_from_slice(&ignore);
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [13, act, 0, 8, 0, 0]), 0);
    let (r, w) = pipe(&mut s, out, 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [r as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 2, 0, 0, 0]), -EPIPE);
}

#[test]
fn pipe2_checks_its_flags_and_its_limits() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let buf = rig.area(8);
    let mut s = rig.sealed();
    assert_eq!(
        ret(&mut s, nr::PIPE2, [out, 0o100, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(ret(&mut s, nr::PIPE2, [8, 0, 0, 0, 0, 0]), -errno::EFAULT);
    let (r, w) = pipe(&mut s, out, O_NONBLOCK | O_CLOEXEC);
    assert_eq!(ret(&mut s, nr::FCNTL, [r as u64, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [w as u64, F_GETFL, 0, 0, 0, 0]) as u64,
        1 | O_NONBLOCK
    );
    assert_eq!(
        ret(&mut s, nr::READ, [r as u64, buf, 1, 0, 0, 0]),
        -errno::EAGAIN
    );
    // A pipe lives while either end is open: 31 of them, each with only its read end, then none.
    assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    for _ in 1..PIPES {
        let (_, w) = pipe(&mut s, out, 0);
        assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    }
    assert_eq!(ret(&mut s, nr::PIPE2, [out, 0, 0, 0, 0, 0]), -ENFILE);
    // A memory with no room for pipes refuses them.
    let mut rig = Rig::new();
    let out = rig.area(8);
    let mem = SliceMemory::new(PROGRAM_BASE, &mut rig.program, IMAGE_BASE, &rig.image);
    let mut s = Sentry::new(
        Image::open(&rig.image).unwrap(),
        mem,
        ReadSet::new(&rig.bits, &rig.misses),
    );
    assert_eq!(ret(&mut s, nr::PIPE2, [out, 0, 0, 0, 0, 0]), -errno::ENOMEM);
}

#[test]
fn a_read_of_an_empty_pipe_waits_for_a_write() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"late");
    let buf = rig.area(64);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    let word = SLICE_WAIT_WORDS;
    let seq = s.memory().wait_word(0);
    let wait = Wait {
        addr: word,
        value: seq,
        bitset: u32::MAX,
        timeout_ns: None,
    };
    assert_eq!(
        s.syscall(nr::READ, [r as u64, buf, 64, 0, 0, 0]),
        Step::Block(wait)
    );
    assert_eq!(s.wake_due(), None, "nothing changed yet");
    // Another thread writes: the counter moves on and the waiter is woken after the call.
    s.on_thread(1);
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 4, 0, 0, 0]), 4);
    assert_ne!(s.memory().wait_word(0), seq);
    assert_eq!(
        s.wake_due(),
        Some(Wake {
            addr: word,
            count: i32::MAX as u32,
            bitset: u32::MAX
        })
    );
    assert_eq!(s.wake_due(), None);
    // The same call, asked again, reads it.
    s.on_thread(0);
    assert_eq!(read(&mut s, r, buf, 64), b"late");
    // A change with no waiter wakes nobody.
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 4, 0, 0, 0]), 4);
    assert_eq!(s.wake_due(), None);
    // The counter is the sentry's: the program cannot wait or wake on it.
    const FUTEX_WAIT: u64 = 0;
    let seq = u64::from(s.memory().wait_word(0));
    assert_eq!(
        s.syscall(nr::FUTEX, [word, FUTEX_WAIT, seq, 0, 0, 0]),
        Step::Return(-errno::EFAULT)
    );
}

#[test]
fn a_blocking_write_waits_for_room_and_answers_every_byte() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let data = rig.put(&big);
    let buf = rig.area(PIPE_SIZE);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    // 100,000 bytes: 64 KiB fit, then the writer waits.
    let first = s.syscall(nr::WRITE, [w as u64, data, 100_000, 0, 0, 0]);
    assert!(matches!(first, Step::Block(_)), "{first:?}");
    s.on_thread(1);
    let got = read(&mut s, r, buf, PIPE_SIZE as u64);
    assert_eq!(got, big[..PIPE_SIZE]);
    assert!(s.wake_due().is_some(), "the writer waits for room");
    // Asked again, the write goes on from where it stopped and answers the whole count.
    s.on_thread(0);
    assert_eq!(
        ret(&mut s, nr::WRITE, [w as u64, data, 100_000, 0, 0, 0]),
        100_000
    );
    s.on_thread(1);
    let rest = read(&mut s, r, buf, PIPE_SIZE as u64);
    assert_eq!(rest, big[PIPE_SIZE..], "in order, nothing twice");
}

#[test]
fn a_small_write_is_whole_or_waits() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let fill = vec![7u8; PIPE_SIZE - 100];
    let data = rig.put(&fill);
    let count = rig.area(4);
    let mut s = rig.sealed();
    let (_r, w) = pipe(&mut s, out, 0);
    assert_eq!(
        ret(
            &mut s,
            nr::WRITE,
            [w as u64, data, fill.len() as u64, 0, 0, 0]
        ),
        fill.len() as i64
    );
    // 200 bytes do not fit in the 100 left: none is written, and the writer waits.
    let step = s.syscall(nr::WRITE, [w as u64, data, 200, 0, 0, 0]);
    assert!(matches!(step, Step::Block(_)), "{step:?}");
    assert_eq!(
        ret(&mut s, nr::IOCTL, [w as u64, FIONREAD, count, 0, 0, 0]),
        0
    );
    assert_eq!(
        s.memory().bytes(count, 4).unwrap(),
        (fill.len() as u32).to_le_bytes(),
        "a write of up to PIPE_BUF is whole"
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [w as u64, F_SETFL, O_NONBLOCK, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::WRITE, [w as u64, data, 200, 0, 0, 0]),
        -errno::EAGAIN
    );
    // Without O_NONBLOCK's whole rule, a large non-blocking write takes what fits.
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, data, 8000, 0, 0, 0]), 100);
}

#[test]
fn a_gathered_write_reaches_a_pipe_in_order() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let (a, b) = (rig.put(b"one "), rig.put(b"two"));
    let iov = rig.put(
        &[
            a.to_le_bytes(),
            4u64.to_le_bytes(),
            b.to_le_bytes(),
            3u64.to_le_bytes(),
        ]
        .concat(),
    );
    let buf = rig.area(64);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    assert_eq!(ret(&mut s, nr::WRITEV, [w as u64, iov, 2, 0, 0, 0]), 7);
    assert_eq!(read(&mut s, r, buf, 64), b"one two");
    assert_eq!(
        ret(&mut s, nr::WRITEV, [w as u64, iov, 1025, 0, 0, 0]),
        -errno::EINVAL
    );
}

#[test]
fn poll_reports_a_pipe_as_it_is() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let fds = rig.area(16);
    let zero = rig.put(&[0u8; 16]);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    let poll = |s: &mut Sentry<'_, SliceMemory<'_>>| -> (u16, u16) {
        let mut entries = Vec::new();
        for fd in [r, w] {
            entries.extend_from_slice(&(fd as i32).to_le_bytes());
            entries.extend_from_slice(&(POLLIN | POLLOUT).to_le_bytes());
            entries.extend_from_slice(&0u16.to_le_bytes());
        }
        s.memory_mut()
            .bytes_mut(fds, 16)
            .unwrap()
            .copy_from_slice(&entries);
        let _ = s.syscall(nr::PPOLL, [fds, 2, zero, 0, 8, 0]);
        let b = s.memory().bytes(fds, 16).unwrap();
        (
            u16::from_le_bytes(b[6..8].try_into().unwrap()),
            u16::from_le_bytes(b[14..16].try_into().unwrap()),
        )
    };
    assert_eq!(
        poll(&mut s),
        (0, POLLOUT),
        "empty: only the write end is ready"
    );
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    assert_eq!(poll(&mut s), (POLLIN, POLLOUT));
    assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    let (rev, _) = poll(&mut s);
    assert_eq!(rev, POLLIN | POLLHUP, "bytes, and no writer");
    let (r2, w2) = pipe(&mut s, out, 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [r2 as u64, 0, 0, 0, 0, 0]), 0);
    let _ = r;
    let entries = [(w2 as i32).to_le_bytes(), [0x4, 0, 0, 0]].concat();
    s.memory_mut()
        .bytes_mut(fds, 8)
        .unwrap()
        .copy_from_slice(&entries);
    let _ = s.syscall(nr::PPOLL, [fds, 1, zero, 0, 8, 0]);
    let b = s.memory().bytes(fds, 8).unwrap();
    assert_eq!(
        u16::from_le_bytes(b[6..8].try_into().unwrap()),
        POLLOUT | POLLERR,
        "no reader"
    );
}

/// The wait word of a waiting `poll` and its address (ADR 0040): the last of the wait words.
fn poll_word(s: &Sentry<'_, SliceMemory<'_>>) -> (u64, u32) {
    let last = belljar_linux::WAIT_WORDS - 1;
    (
        SLICE_WAIT_WORDS + 4 * last as u64,
        s.memory().wait_word(last),
    )
}

/// One `pollfd` for `fd` asking for `events`, at `at`.
fn pollfd(s: &mut Sentry<'_, SliceMemory<'_>>, at: u64, fd: i64, events: u16) {
    let mut entry = (fd as i32).to_le_bytes().to_vec();
    entry.extend_from_slice(&events.to_le_bytes());
    entry.extend_from_slice(&0u16.to_le_bytes());
    s.memory_mut()
        .bytes_mut(at, 8)
        .unwrap()
        .copy_from_slice(&entry);
}

fn revents(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> u16 {
    u16::from_le_bytes(s.memory().bytes(at + 6, 2).unwrap().try_into().unwrap())
}

#[test]
fn a_poll_with_nothing_ready_waits_for_a_change_of_a_pipe() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let fds = rig.area(8);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    pollfd(&mut s, fds, r, POLLIN);
    let (addr, seq) = poll_word(&s);
    let wait = Wait {
        addr,
        value: seq,
        bitset: u32::MAX,
        timeout_ns: None,
    };
    // No limit and nothing ready: the thread waits on the poll word.
    assert_eq!(
        s.syscall(nr::PPOLL, [fds, 1, 0, 0, 8, 0]),
        Step::Block(wait)
    );
    assert_eq!(s.wake_due(), None, "nothing changed yet");
    // Another thread writes: the poll word moves on and its waiters are woken after the call.
    s.on_thread(1);
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    assert_ne!(poll_word(&s).1, seq);
    assert_eq!(
        s.wake_due(),
        Some(Wake {
            addr,
            count: i32::MAX as u32,
            bitset: u32::MAX
        })
    );
    assert_eq!(s.wake_due(), None);
    // The same call, asked again, finds the byte.
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, 0, 0, 8, 0]), 1);
    assert_eq!(revents(&s, fds), POLLIN);
    // No poll waits, so a change wakes nobody.
    assert_eq!(ret(&mut s, nr::READ, [r as u64, text, 1, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    assert_eq!(s.wake_due(), None);
}

#[test]
fn a_poll_is_woken_by_the_close_of_the_writer() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let fds = rig.area(8);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    pollfd(&mut s, fds, r, POLLIN);
    assert!(matches!(
        s.syscall(nr::PPOLL, [fds, 1, 0, 0, 8, 0]),
        Step::Block(_)
    ));
    s.on_thread(1);
    assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    assert!(s.wake_due().is_some());
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, 0, 0, 8, 0]), 1);
    assert_eq!(revents(&s, fds), POLLHUP);
}

#[test]
fn a_poll_gives_up_at_its_time_and_keeps_it_across_wakes() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let fds = rig.area(8);
    let mut limit = [0u8; 16];
    limit[8..].copy_from_slice(&5_000_000u64.to_le_bytes());
    let limit = rig.put(&limit);
    let mut s = rig.sealed().with_clock(Clock {
        epoch_ns: 0,
        start: 0,
        frequency: 1_000_000_000,
    });
    let (r, _w) = pipe(&mut s, out, 0);
    pollfd(&mut s, fds, r, POLLIN);
    let (addr, seq) = poll_word(&s);
    let wait = |ns| Wait {
        addr,
        value: seq,
        bitset: u32::MAX,
        timeout_ns: Some(ns),
    };
    s.at(1_000);
    assert_eq!(
        s.syscall(nr::PPOLL, [fds, 1, limit, 0, 8, 0]),
        Step::Block(wait(5_000_000))
    );
    // Asked again after 3 ms, it waits for what is left, not for 5 ms more.
    s.at(1_000 + 3_000_000);
    assert_eq!(
        s.syscall(nr::PPOLL, [fds, 1, limit, 0, 8, 0]),
        Step::Block(wait(2_000_000))
    );
    // At its time it answers 0 events.
    s.at(1_000 + 5_000_000);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, limit, 0, 8, 0]), 0);
    assert_eq!(revents(&s, fds), 0);
    // The next poll has its own time.
    s.at(9_000_000);
    assert_eq!(
        s.syscall(nr::PPOLL, [fds, 1, limit, 0, 8, 0]),
        Step::Block(wait(5_000_000))
    );
}

#[test]
fn a_poll_that_finds_something_ready_forgets_its_time() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let fds = rig.area(8);
    let mut limit = [0u8; 16];
    limit[8..].copy_from_slice(&5_000_000u64.to_le_bytes());
    let limit = rig.put(&limit);
    let mut s = rig.sealed().with_clock(Clock {
        epoch_ns: 0,
        start: 0,
        frequency: 1_000_000_000,
    });
    let (r, w) = pipe(&mut s, out, 0);
    pollfd(&mut s, fds, r, POLLIN);
    s.at(1_000);
    assert!(matches!(
        s.syscall(nr::PPOLL, [fds, 1, limit, 0, 8, 0]),
        Step::Block(_)
    ));
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, limit, 0, 8, 0]), 1);
    // A later poll with no limit does not inherit the old one, even long after it.
    assert_eq!(ret(&mut s, nr::READ, [r as u64, text, 1, 0, 0, 0]), 1);
    s.at(1_000 + 60_000_000_000);
    let step = s.syscall(nr::PPOLL, [fds, 1, 0, 0, 8, 0]);
    assert!(
        matches!(
            step,
            Step::Block(Wait {
                timeout_ns: None,
                ..
            })
        ),
        "{step:?}"
    );
}
