//! Open-file descriptions, the standard streams among them, and pipes, decided against
//! a fake program memory with the pipes' buffers.

use std::sync::atomic::AtomicU64;

use poet_vm_image::layer::{Capacity, Layer, LayerLayout};
use poet_vm_image::{DEFAULT_MISSES, Image, ReadSet};
use poet_vm_linux::{
    Clock, LayerZone, PIPE_SIZE, PIPES, PIPES_PER_BLOCK, SLICE_WAIT_WORDS, Sentry, SliceMemory,
    Step, Wait, Wake, errno, nr,
};
use poet_vm_testkit::image::FakeTree;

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
    table: Box<poet_vm_linux::Processes>,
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
        let image = poet_vm_testkit::image::image_of(&t, 1);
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
            table: Box::new(poet_vm_linux::Processes::NEW),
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
            &mut self.table,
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
            &mut self.table,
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

use poet_vm_linux::Memory;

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
        ret(
            &mut s,
            nr::DUP3,
            [a as u64, poet_vm_linux::FDS as u64, 0, 0, 0, 0]
        ),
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
        s.syscall(nr::READ, [0, buf, 4, 0, 0, 0]),
        Step::Forward {
            nr: nr::READ,
            args: [0, buf, 4, 0, 0, 0]
        },
        "the input is the host's"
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
    // (its default ends the process).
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
    // A pipe lives while either end is open: 511 of them, each with only its read end, then none.
    // Their buffers are backed a 2 MiB block of 32 at a time, the first block for the first 32.
    assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(s.memory().pipe_blocks(), 0b1);
    for i in 1..PIPES {
        let (_, w) = pipe(&mut s, out, 0);
        assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
        let blocks = i / PIPES_PER_BLOCK + 1;
        assert_eq!(
            s.memory().pipe_blocks(),
            (1 << blocks) - 1,
            "after pipe {i}"
        );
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
        &mut rig.table,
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
fn waiters_on_the_last_pipes_and_on_the_poll_word_are_woken_in_order() {
    // The wake bits span eight words: pipes past the 128 a `u128` held, and the poll word at
    // bit 511.
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let buf = rig.area(8);
    let fds = rig.area(8);
    let mut s = rig.sealed();
    let mut ends = Vec::new();
    for _ in 0..PIPES {
        let (r, w) = pipe(&mut s, out, 0);
        // Only the last 300 keep their write ends, so the descriptions last.
        if ends.len() < PIPES - 300 {
            assert_eq!(ret(&mut s, nr::CLOSE, [w as u64, 0, 0, 0, 0, 0]), 0);
        }
        ends.push((r, w));
    }
    let wait_on = |s: &mut Sentry<'_, SliceMemory<'_>>, thread: u32, p: usize| {
        s.on_thread(thread);
        let word = SLICE_WAIT_WORDS + 4 * p as u64;
        match s.syscall(nr::READ, [ends[p].0 as u64, buf, 1, 0, 0, 0]) {
            Step::Block(wait) => assert_eq!(wait.addr, word, "pipe {p}"),
            other => panic!("a read of pipe {p} gave {other:?}"),
        }
        word
    };
    let high = wait_on(&mut s, 0, PIPES - 1);
    let middle = wait_on(&mut s, 1, 300);
    // A poll waits on the last pipe too.
    pollfd(&mut s, fds, ends[PIPES - 1].0, POLLIN);
    s.on_thread(2);
    let (poll, _) = poll_word(&s);
    assert!(matches!(
        s.syscall(nr::PPOLL, [fds, 1, 0, 0, 8, 0]),
        Step::Block(_)
    ));
    s.on_thread(3);
    for p in [PIPES - 1, 300] {
        assert_eq!(
            ret(&mut s, nr::WRITE, [ends[p].1 as u64, text, 1, 0, 0, 0]),
            1
        );
    }
    let woken: Vec<u64> = core::iter::from_fn(|| s.wake_due())
        .map(|w| w.addr)
        .collect();
    assert_eq!(
        woken,
        [middle, high, poll],
        "lowest bit first, the poll word last"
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

/// The wait word of a waiting `poll` and its address: the last of the wait words.
fn poll_word(s: &Sentry<'_, SliceMemory<'_>>) -> (u64, u32) {
    let last = poet_vm_linux::WAIT_WORDS - 1;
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
    // The next poll has its own time. The kernel wrote the time left (none) into the limit, as
    // Linux's does, so the program gives it again.
    s.memory_mut()
        .bytes_mut(limit + 8, 8)
        .unwrap()
        .copy_from_slice(&5_000_000u64.to_le_bytes());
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

const AF_UNIX: u64 = 1;
const SOCK_STREAM: u64 = 1;
const SOCK_DGRAM: u64 = 2;
const SOCK_SEQPACKET: u64 = 5;
const MSG_DONTWAIT: u64 = 0x40;
const MSG_NOSIGNAL: u64 = 0x4000;
const MSG_PEEK: u64 = 2;
const SIGPIPE: u64 = 13;
const SIG_IGN: u64 = 1;
const ENOTSOCK: i64 = 88;
const EISCONN: i64 = 106;
const S_IFSOCK: u32 = 0o140000;

/// A pair of connected sockets, as `socketpair` makes them.
fn socketpair(s: &mut Sentry<'_, SliceMemory<'_>>, out: u64, kind: u64) -> (i64, i64) {
    assert_eq!(ret(s, nr::SOCKETPAIR, [AF_UNIX, kind, 0, out, 0, 0]), 0);
    let b = s.memory().bytes(out, 8).unwrap();
    (
        i64::from(i32::from_le_bytes(b[..4].try_into().unwrap())),
        i64::from(i32::from_le_bytes(b[4..].try_into().unwrap())),
    )
}

fn send(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, buf: u64, n: u64, flags: u64) -> Step {
    s.syscall(nr::SENDTO, [fd as u64, buf, n, flags, 0, 0])
}

fn recv(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, buf: u64, n: u64, flags: u64) -> Step {
    s.syscall(nr::RECVFROM, [fd as u64, buf, n, flags, 0, 0])
}

#[test]
fn a_socket_pair_carries_bytes_both_ways_as_two_pipes() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let ping = rig.put(b"ping");
    let pong = rig.put(b"pong!");
    let buf = rig.area(64);
    let mut s = rig.sealed();
    for kind in [SOCK_STREAM, SOCK_SEQPACKET] {
        let (a, b) = socketpair(&mut s, out, kind);
        assert_ne!(a, b);
        assert_eq!(ret(&mut s, nr::WRITE, [a as u64, ping, 4, 0, 0, 0]), 4);
        assert_eq!(read(&mut s, b, buf, 64), b"ping");
        assert_eq!(send(&mut s, b, pong, 5, 0), Step::Return(5));
        assert_eq!(recv(&mut s, a, buf, 64, 0), Step::Return(5));
        assert_eq!(s.memory().bytes(buf, 5).unwrap(), b"pong!");
        // A direction is its own: what a wrote is not what a reads.
        assert_eq!(ret(&mut s, nr::WRITE, [a as u64, ping, 4, 0, 0, 0]), 4);
        assert_eq!(
            recv(&mut s, a, buf, 64, MSG_DONTWAIT),
            Step::Return(-errno::EAGAIN)
        );
        for fd in [a, b] {
            assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
        }
    }
}

#[test]
fn socketpair_checks_its_arguments_and_gives_its_flags() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let buf = rig.area(8);
    let mut s = rig.sealed();
    let call = |s: &mut Sentry<'_, SliceMemory<'_>>, d, k, p, o| {
        ret(s, nr::SOCKETPAIR, [d, k, p, o, 0, 0])
    };
    assert_eq!(call(&mut s, 2, SOCK_STREAM, 0, out), -97, "AF_INET");
    assert_eq!(call(&mut s, AF_UNIX, SOCK_DGRAM, 0, out), -94, "datagrams");
    assert_eq!(call(&mut s, AF_UNIX, 3, 0, out), -94, "raw");
    assert_eq!(call(&mut s, AF_UNIX, SOCK_STREAM, 6, out), -93, "protocol");
    assert_eq!(
        call(&mut s, AF_UNIX, SOCK_STREAM | 0x1_0000, 0, out),
        -errno::EINVAL
    );
    assert_eq!(
        call(&mut s, AF_UNIX, SOCK_STREAM, 0, 0x10),
        -errno::EFAULT,
        "the pair goes where the program says"
    );
    // The network stays out of reach.
    assert_eq!(
        ret(&mut s, nr::SOCKET, [AF_UNIX, SOCK_STREAM, 0, 0, 0, 0]),
        -errno::EACCES
    );
    let (a, b) = socketpair(&mut s, out, SOCK_SEQPACKET | O_CLOEXEC | O_NONBLOCK);
    for fd in [a, b] {
        assert_eq!(ret(&mut s, nr::FCNTL, [fd as u64, F_GETFD, 0, 0, 0, 0]), 1);
        let flags = ret(&mut s, nr::FCNTL, [fd as u64, F_GETFL, 0, 0, 0, 0]) as u64;
        assert_eq!(flags & O_NONBLOCK, O_NONBLOCK);
        assert_eq!(flags & 3, 2, "read and write");
    }
    assert_eq!(
        ret(&mut s, nr::READ, [a as u64, buf, 8, 0, 0, 0]),
        -errno::EAGAIN
    );
}

#[test]
fn a_receive_waits_for_the_peer_and_ends_when_the_peer_closes() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"late");
    let buf = rig.area(16);
    let mut s = rig.sealed();
    let (a, b) = socketpair(&mut s, out, SOCK_SEQPACKET);
    // Nothing to read: the call waits, and the peer's write wakes it.
    assert!(matches!(recv(&mut s, a, buf, 16, 0), Step::Block(_)));
    assert_eq!(s.wake_due(), None);
    s.on_thread(1);
    assert_eq!(send(&mut s, b, text, 4, 0), Step::Return(4));
    assert!(s.wake_due().is_some());
    s.on_thread(0);
    assert_eq!(recv(&mut s, a, buf, 16, 0), Step::Return(4));
    // Then it waits again, and the peer's close ends it: the read is 0, as for a pipe.
    assert!(matches!(recv(&mut s, a, buf, 16, 0), Step::Block(_)));
    s.on_thread(1);
    assert_eq!(ret(&mut s, nr::CLOSE, [b as u64, 0, 0, 0, 0, 0]), 0);
    assert!(s.wake_due().is_some());
    s.on_thread(0);
    assert_eq!(recv(&mut s, a, buf, 16, 0), Step::Return(0));
}

#[test]
fn a_send_to_a_closed_peer_is_epipe_and_raises_sigpipe_unless_asked_not_to() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let act = rig.put(&[SIG_IGN.to_le_bytes(), [0; 8], [0; 8], [0; 8]].concat());
    let mut s = rig.sealed();
    let (a, b) = socketpair(&mut s, out, SOCK_STREAM);
    assert_eq!(ret(&mut s, nr::CLOSE, [b as u64, 0, 0, 0, 0, 0]), 0);
    // With the signal not asked for, and the default action, the write is just refused.
    assert_eq!(send(&mut s, a, text, 1, MSG_NOSIGNAL), Step::Return(-EPIPE));
    // Without it, the default action of SIGPIPE ends the world's first process.
    assert!(matches!(
        send(&mut s, a, text, 1, 0),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            ..
        }
    ));
    // Ignored, the signal is dropped and the call is EPIPE, with or without the flag.
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [SIGPIPE, act, 0, 8, 0, 0]), 0);
    assert_eq!(send(&mut s, a, text, 1, 0), Step::Return(-EPIPE));
    assert_eq!(ret(&mut s, nr::WRITE, [a as u64, text, 1, 0, 0, 0]), -EPIPE);
}

#[test]
fn a_socket_refuses_what_it_does_not_carry_and_what_is_not_a_socket() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let pipes = rig.area(8);
    let text = rig.put(b"x");
    let buf = rig.area(16);
    let len = rig.put(&7u32.to_le_bytes());
    let mut s = rig.sealed();
    let (a, _b) = socketpair(&mut s, out, SOCK_STREAM);
    assert_eq!(
        recv(&mut s, a, buf, 8, MSG_PEEK),
        Step::Return(-errno::ENOTSUP)
    );
    assert_eq!(
        s.syscall(nr::SENDTO, [a as u64, text, 1, 0, buf, 16]),
        Step::Return(-EISCONN),
        "a connected socket is given no destination"
    );
    assert_eq!(
        send(&mut s, a, text, 1, 0x1),
        Step::Return(-errno::ENOTSUP),
        "MSG_OOB"
    );
    // Not a socket: a pipe, and a descriptor that is not open.
    let (r, w) = pipe(&mut s, pipes, 0);
    assert_eq!(recv(&mut s, r, buf, 8, 0), Step::Return(-ENOTSOCK));
    assert_eq!(send(&mut s, w, text, 1, 0), Step::Return(-ENOTSOCK));
    assert_eq!(recv(&mut s, 40, buf, 8, 0), Step::Return(-errno::EBADF));
    assert_eq!(
        ret(&mut s, nr::GETSOCKNAME, [r as u64, buf, len, 0, 0, 0]),
        -ENOTSOCK
    );
}

#[test]
fn a_socket_has_a_socket_stat_no_name_and_is_not_seekable() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"xyz");
    let st = rig.area(128);
    let name = rig.area(16);
    let len = rig.put(&16u32.to_le_bytes());
    let small = rig.put(&1u32.to_le_bytes());
    let mut s = rig.sealed();
    let (a, b) = socketpair(&mut s, out, SOCK_STREAM);
    assert_eq!(ret(&mut s, nr::FSTAT, [a as u64, st, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(st + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode & 0o170000, S_IFSOCK);
    assert_eq!(
        ret(&mut s, nr::LSEEK, [a as u64, 0, SEEK_SET, 0, 0, 0]),
        -errno::ESPIPE
    );
    // FIONREAD: the bytes the peer wrote.
    assert_eq!(ret(&mut s, nr::WRITE, [b as u64, text, 3, 0, 0, 0]), 3);
    assert_eq!(ret(&mut s, nr::IOCTL, [a as u64, FIONREAD, st, 0, 0, 0]), 0);
    assert_eq!(
        u32::from_le_bytes(s.memory().bytes(st, 4).unwrap().try_into().unwrap()),
        3
    );
    // No name: the family, and a length of 2; a short buffer is cut and the length still 2.
    for call in [nr::GETSOCKNAME, nr::GETPEERNAME] {
        assert_eq!(ret(&mut s, call, [a as u64, name, len, 0, 0, 0]), 0);
        assert_eq!(s.memory().bytes(name, 2).unwrap(), 1u16.to_le_bytes());
        assert_eq!(s.memory().bytes(len, 4).unwrap(), 2u32.to_le_bytes());
        s.memory_mut()
            .bytes_mut(len, 4)
            .unwrap()
            .copy_from_slice(&16u32.to_le_bytes());
    }
    assert_eq!(
        ret(&mut s, nr::GETSOCKNAME, [a as u64, name, small, 0, 0, 0]),
        0
    );
    assert_eq!(s.memory().bytes(small, 4).unwrap(), 2u32.to_le_bytes());
}

#[test]
fn poll_reports_a_socket_as_it_is() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let buf = rig.area(8);
    let fds = rig.area(8);
    let zero = rig.put(&[0u8; 16]);
    let mut s = rig.sealed();
    let (a, b) = socketpair(&mut s, out, SOCK_SEQPACKET);
    let poll = |s: &mut Sentry<'_, SliceMemory<'_>>| {
        pollfd(s, fds, a, POLLIN | POLLOUT);
        let _ = ret(s, nr::PPOLL, [fds, 1, zero, 0, 8, 0]);
        revents(s, fds)
    };
    assert_eq!(poll(&mut s), POLLOUT, "empty: only writable");
    assert_eq!(send(&mut s, b, text, 1, 0), Step::Return(1));
    assert_eq!(poll(&mut s), POLLIN | POLLOUT);
    assert_eq!(recv(&mut s, a, buf, 8, 0), Step::Return(1));
    // The peer closes: readable (a read answers 0) and hung up.
    assert_eq!(ret(&mut s, nr::CLOSE, [b as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(poll(&mut s), POLLIN | POLLOUT | POLLHUP);
}

#[test]
fn a_poll_waits_for_a_socket_and_a_duplicate_keeps_the_pair_open() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let fds = rig.area(8);
    let mut s = rig.sealed();
    let (a, b) = socketpair(&mut s, out, SOCK_STREAM);
    pollfd(&mut s, fds, a, POLLIN);
    assert!(matches!(
        s.syscall(nr::PPOLL, [fds, 1, 0, 0, 8, 0]),
        Step::Block(_)
    ));
    s.on_thread(1);
    assert_eq!(send(&mut s, b, text, 1, 0), Step::Return(1));
    assert!(s.wake_due().is_some());
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, 0, 0, 8, 0]), 1);
    // A duplicate names the same description: closing one name of b leaves the pair open.
    let dup = ret(&mut s, nr::DUP, [b as u64, 0, 0, 0, 0, 0]);
    assert!(dup > 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [b as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(send(&mut s, a, text, 1, 0), Step::Return(1));
    assert_eq!(ret(&mut s, nr::CLOSE, [dup as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        send(&mut s, a, text, 1, MSG_NOSIGNAL),
        Step::Return(-EPIPE),
        "the last name closed it"
    );
}

#[test]
fn socket_pairs_use_two_pipes_each_and_give_them_back() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let mut s = rig.sealed();
    let mut open = Vec::new();
    // 511 pipes make 255 pairs; the 256th has one pipe left.
    for _ in 0..PIPES / 2 {
        open.push(socketpair(&mut s, out, SOCK_STREAM));
    }
    assert_eq!(
        ret(&mut s, nr::SOCKETPAIR, [AF_UNIX, SOCK_STREAM, 0, out, 0, 0]),
        -ENFILE
    );
    // Closing both of a pair frees its two pipes.
    let (a, b) = open.pop().unwrap();
    for fd in [a, b] {
        assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    }
    let _ = socketpair(&mut s, out, SOCK_STREAM);
}

/// An `fd_set` of 1,024 bits naming `fds`, at `at`.
fn fd_set(s: &mut Sentry<'_, SliceMemory<'_>>, at: u64, fds: &[i64]) {
    let mut words = [0u64; 16];
    for &fd in fds {
        words[fd as usize / 64] |= 1 << (fd % 64);
    }
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    s.memory_mut()
        .bytes_mut(at, 128)
        .unwrap()
        .copy_from_slice(&bytes);
}

/// The descriptors an `fd_set` at `at` names.
fn fds_in(s: &Sentry<'_, SliceMemory<'_>>, at: u64) -> Vec<i64> {
    let b = s.memory().bytes(at, 128).unwrap();
    (0..1024)
        .filter(|&fd| b[fd / 8] & (1 << (fd % 8)) != 0)
        .map(|fd| fd as i64)
        .collect()
}

#[test]
fn a_select_reports_each_set_as_poll_does_and_writes_it_back() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let (rd, wr, ex) = (rig.area(128), rig.area(128), rig.area(128));
    let zero = rig.put(&[0; 16]);
    let mut s = rig.sealed();
    let (r, w) = pipe(&mut s, out, 0);
    let (r2, _w2) = pipe(&mut s, out, 0);
    // Nothing to read yet; the write end takes bytes; standard input is hung up, so readable.
    fd_set(&mut s, rd, &[0, r, r2]);
    fd_set(&mut s, wr, &[1, w]);
    fd_set(&mut s, ex, &[r, w]);
    let n = (w.max(r2) + 1) as u64;
    assert_eq!(ret(&mut s, nr::PSELECT6, [n, rd, wr, ex, zero, 0]), 3);
    assert_eq!(fds_in(&s, rd), vec![0]);
    assert_eq!(fds_in(&s, wr), vec![1, w]);
    assert_eq!(fds_in(&s, ex), Vec::<i64>::new(), "nothing is an exception");
    // A byte in the pipe: its read end is ready too.
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    fd_set(&mut s, rd, &[r, r2]);
    assert_eq!(ret(&mut s, nr::PSELECT6, [n, rd, 0, 0, zero, 0]), 1);
    assert_eq!(fds_in(&s, rd), vec![r]);
    // Nothing ready and a time of 0: 0, and the set emptied.
    fd_set(&mut s, rd, &[r2]);
    assert_eq!(ret(&mut s, nr::PSELECT6, [n, rd, 0, 0, zero, 0]), 0);
    assert_eq!(fds_in(&s, rd), Vec::<i64>::new());
    // A descriptor at or past `nfds` is not looked at, even when named.
    fd_set(&mut s, rd, &[r2, r]);
    assert_eq!(ret(&mut s, nr::PSELECT6, [r as u64, rd, 0, 0, zero, 0]), 0);
}

#[test]
fn a_select_refuses_what_linux_refuses() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let rd = rig.area(128);
    let zero = rig.put(&[0; 16]);
    let mut bad_time = [0u8; 16];
    bad_time[8..].copy_from_slice(&1_000_000_000u64.to_le_bytes());
    let bad_time = rig.put(&bad_time);
    let mut s = rig.sealed();
    let (r, _w) = pipe(&mut s, out, 0);
    let n = (r + 1) as u64;
    fd_set(&mut s, rd, &[r]);
    // `nfds` is an `int`: a negative one is EINVAL, and one past the table is read as the table.
    assert_eq!(
        ret(
            &mut s,
            nr::PSELECT6,
            [u64::from(u32::MAX), rd, 0, 0, zero, 0]
        ),
        -errno::EINVAL
    );
    assert_eq!(ret(&mut s, nr::PSELECT6, [1 << 20, 0, 0, 0, zero, 0]), 0);
    // A time with 10^9 nanoseconds, a set or a time the program cannot read.
    assert_eq!(
        ret(&mut s, nr::PSELECT6, [n, rd, 0, 0, bad_time, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::PSELECT6, [n, 8, 0, 0, zero, 0]),
        -errno::EFAULT
    );
    assert_eq!(
        ret(&mut s, nr::PSELECT6, [n, rd, 0, 0, 8, 0]),
        -errno::EFAULT
    );
    // A descriptor named and not open is EBADF.
    fd_set(&mut s, rd, &[r, 40]);
    assert_eq!(
        ret(&mut s, nr::PSELECT6, [41, rd, 0, 0, zero, 0]),
        -errno::EBADF
    );
    assert_eq!(fds_in(&s, rd), vec![r, 40], "a refused call leaves the set");
}

#[test]
fn a_select_waits_keeps_its_sets_and_gives_back_the_time_left() {
    let mut rig = Rig::new();
    let out = rig.area(8);
    let text = rig.put(b"x");
    let rd = rig.area(128);
    let mut limit = [0u8; 16];
    limit[8..].copy_from_slice(&5_000_000u64.to_le_bytes());
    let limit = rig.put(&limit);
    let mut s = rig.sealed().with_clock(Clock {
        epoch_ns: 0,
        start: 0,
        frequency: 1_000_000_000,
    });
    let (r, w) = pipe(&mut s, out, 0);
    let n = (r + 1) as u64;
    fd_set(&mut s, rd, &[r]);
    let (addr, seq) = poll_word(&s);
    // Nothing ready: it waits on the poll word, for its limit, and leaves the set as asked.
    s.at(1_000);
    assert_eq!(
        s.syscall(nr::PSELECT6, [n, rd, 0, 0, limit, 0]),
        Step::Block(Wait {
            addr,
            value: seq,
            bitset: u32::MAX,
            timeout_ns: Some(5_000_000),
        })
    );
    assert_eq!(fds_in(&s, rd), vec![r]);
    // A byte 2 ms later: asked again, it finds it and writes the 3 ms left into its time.
    s.at(1_000 + 2_000_000);
    assert_eq!(ret(&mut s, nr::WRITE, [w as u64, text, 1, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::PSELECT6, [n, rd, 0, 0, limit, 0]), 1);
    assert_eq!(fds_in(&s, rd), vec![r]);
    let t = s.memory().bytes(limit, 16).unwrap();
    assert_eq!(u64::from_le_bytes(t[..8].try_into().unwrap()), 0);
    assert_eq!(u64::from_le_bytes(t[8..].try_into().unwrap()), 3_000_000);
    // With no time given it waits for ever.
    assert_eq!(ret(&mut s, nr::READ, [r as u64, text, 1, 0, 0, 0]), 1);
    assert!(matches!(
        s.syscall(nr::PSELECT6, [n, rd, 0, 0, 0, 0]),
        Step::Block(Wait {
            timeout_ns: None,
            ..
        })
    ));
}

#[test]
fn a_poll_gives_back_the_time_left_too() {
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
    s.at(1_000);
    assert!(matches!(
        s.syscall(nr::PPOLL, [fds, 1, limit, 0, 8, 0]),
        Step::Block(_)
    ));
    // At its time: 0 events, and no time left.
    s.at(1_000 + 5_000_000);
    assert_eq!(ret(&mut s, nr::PPOLL, [fds, 1, limit, 0, 8, 0]), 0);
    assert_eq!(s.memory().bytes(limit, 16).unwrap(), &[0u8; 16]);
}
