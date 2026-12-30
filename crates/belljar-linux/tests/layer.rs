//! The file calls of a world with a layer, against a real carboy image and a real
//! carboy layer in memory: writes, folders, renames, symlinks, the spill protocol, and the calls of
//! a sealed world.

use std::sync::atomic::AtomicU64;

use belljar_image::layer::{Capacity, Layer, LayerLayout, LayerView};
use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::{Clock, LayerZone, Memory, Sentry, SliceMemory, Step, errno, nr};
use belljar_testkit::image::FakeTree;

const PROGRAM_BASE: u64 = 0x4020_0000;
const PROGRAM_SIZE: usize = 0x30_0000;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const O_RDONLY: u64 = 0;
const O_WRONLY: u64 = 1;
const O_RDWR: u64 = 2;
const O_CREAT: u64 = 0o100;
const O_EXCL: u64 = 0o200;
const O_TRUNC: u64 = 0o1000;
const O_APPEND: u64 = 0o2000;
const O_DIRECTORY: u64 = 0o200000;
const AT_REMOVEDIR: u64 = 0x200;
const AT_EMPTY_PATH: u64 = 0x1000;
const PAGE: usize = 16 << 10;

fn tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"README.md", b"hello\n");
    t.folder(b"src");
    t.file(b"src/main.rs", b"fn main() {}\n");
    t.symlink(b"abs", b"/src/main.rs");
    t.symlink(b"srclink", b"/src");
    t
}

fn capacity() -> Capacity {
    Capacity {
        entries: 256,
        path_bytes: 1 << 14,
        extents: 256,
        data_pages: 512,
    }
}

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    layer: Vec<u8>,
    paths: Vec<u8>,
    cursor: usize,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
    table: Box<belljar_linux::Processes>,
    budget: u32,
}

impl Rig {
    fn new(budget: u32) -> Rig {
        Rig::of(&tree(), budget)
    }

    fn of(tree: &FakeTree, budget: u32) -> Rig {
        let image = belljar_testkit::image::image_of(tree, 1);
        let img = Image::open(&image).expect("image");
        let number_space = img.number_space();
        let total = LayerLayout::new(capacity()).unwrap().total as usize;
        let mut layer = vec![0u8; total];
        // The host makes the empty layer, as the platform does with carboy before a run.
        Layer::new(&mut layer, &img, capacity(), budget).expect("layer");
        Rig {
            image,
            program: vec![0u8; PROGRAM_SIZE],
            layer,
            paths: vec![0u8; LayerZone::PATHS_LEN],
            cursor: 0x100,
            bits: (0..ReadSet::words_for(number_space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
            table: Box::new(belljar_linux::Processes::NEW),
            budget,
        }
    }

    fn put(&mut self, bytes: &[u8]) -> u64 {
        let at = self.cursor;
        self.program[at..at + bytes.len()].copy_from_slice(bytes);
        self.cursor = (at + bytes.len() + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    fn path(&mut self, s: &str) -> u64 {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        self.put(&b)
    }

    fn area(&mut self, len: usize) -> u64 {
        let at = self.cursor;
        self.cursor = (at + len + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        self.with_buffers(&mut [])
    }

    fn with_buffers<'a>(&'a mut self, pipes: &'a mut [u8]) -> Sentry<'a, SliceMemory<'a>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_pipes(pipes);
        let zone = LayerZone {
            mem: &mut self.layer,
            budget: self.budget,
            paths: &mut self.paths,
        };
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_layer(zone)
        .with_clock(Clock {
            epoch_ns: 1_700_000_000_000_000_000,
            start: 0,
            frequency: 24_000_000,
        })
    }

    /// As `sentry`, with an arena in the second half of the program's memory for mappings.
    fn sentry_with_arena(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let half = PROGRAM_BASE + (PROGRAM_SIZE as u64 / 2);
        let heap = belljar_linux::heap::Heap::new(half, PROGRAM_BASE + PROGRAM_SIZE as u64)
            .expect("an aligned arena");
        self.sentry().with_heap(heap)
    }

    /// The sealed world: the same image, no layer.
    fn sealed(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image);
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        other => panic!("call {nr} gave {other:?}, not an answer"),
    }
}

fn stream(s: &mut Sentry<'_, SliceMemory<'_>>, flags: u64) -> u64 {
    let fd = ret(s, nr::SOCKET, [1, 1 | flags, 0, 0, 0, 0]);
    assert!(fd >= 3, "socket gave {fd}");
    fd as u64
}

#[test]
fn pathname_streams_keep_their_names_and_exchange_bytes() {
    let mut r = Rig::new(64);
    let server = r.put(b"\x01\0/src/server\0");
    let client = r.put(b"\x01\0/src/client\0");
    let buf = r.area(256);
    let len = r.put(&110u32.to_le_bytes());
    let ping = r.put(b"ping");
    let mut pipes = vec![0; belljar_linux::PIPES * belljar_linux::PIPE_SIZE];
    let mut s = r.with_buffers(&mut pipes);
    let listener = stream(&mut s, 0);
    let peer = stream(&mut s, 0);
    let connect = [peer, server, 14, 0, 0, 0];
    assert_eq!(ret(&mut s, nr::CONNECT, connect), -errno::ENOENT);
    assert_eq!(ret(&mut s, nr::BIND, [listener, server, 110, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::BIND, connect), -98);
    assert_eq!(ret(&mut s, nr::CONNECT, connect), -111);
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, server + 2, buf, 0, 0, 0]),
        0
    );
    let mode = u32::from_le_bytes(s.memory().bytes(buf + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode & 0o170000, 0o140000);
    assert_eq!(ret(&mut s, nr::BIND, [peer, client, 13, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::LISTEN, [listener, 1, 0, 0, 0, 0]), 0);
    let accept = [listener, buf, len, 0o2004000, 0, 0];
    assert!(matches!(s.syscall(nr::ACCEPT4, accept), Step::Block(_)));
    assert_eq!(ret(&mut s, nr::CONNECT, connect), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [peer, ping, 4, 0, 0, 0]), 4);
    let accepted = ret(&mut s, nr::ACCEPT4, accept) as u64;
    assert_eq!(s.memory().bytes(buf, 14).unwrap(), b"\x01\0/src/client\0");
    assert_eq!(ret(&mut s, nr::FCNTL, [accepted, 1, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::READ, [accepted, buf, 4, 0, 0, 0]), 4);
    assert_eq!(s.memory().bytes(buf, 4).unwrap(), b"ping");
    assert_eq!(
        ret(&mut s, nr::READ, [accepted, buf, 4, 0, 0, 0]),
        -errno::EAGAIN
    );
    assert_eq!(ret(&mut s, nr::WRITE, [accepted, ping, 4, 0, 0, 0]), 4);
    assert_eq!(ret(&mut s, nr::READ, [peer, buf, 4, 0, 0, 0]), 4);
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, server + 2, 0, 0, 0, 0]),
        0
    );
    let replacement = stream(&mut s, 0);
    assert_eq!(ret(&mut s, nr::BIND, [replacement, server, 14, 0, 0, 0]), 0);
    let other = stream(&mut s, 0);
    assert_eq!(ret(&mut s, nr::CONNECT, [other, server, 14, 0, 0, 0]), -111);
    for (fd, call) in [(peer, nr::GETPEERNAME), (accepted, nr::GETSOCKNAME)] {
        assert_eq!(ret(&mut s, call, [fd, buf, len, 0, 0, 0]), 0);
        assert_eq!(s.memory().bytes(buf, 14).unwrap(), b"\x01\0/src/server\0");
    }
}

#[test]
fn a_listener_wakes_epoll_and_drops_queued_ends_on_last_close() {
    let mut r = Rig::new(64);
    let addr = r.put(b"\x01\0sock\0");
    let ev = r.put(&[1, 0, 0, 128, 0, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0]);
    let buf = r.area(32);
    let mut pipes = vec![0; belljar_linux::PIPES * belljar_linux::PIPE_SIZE];
    let mut s = r.with_buffers(&mut pipes);
    let fd = stream(&mut s, 0o4000);
    assert_eq!(ret(&mut s, nr::LISTEN, [fd, 0, 0, 0, 0, 0]), -errno::EINVAL);
    for n in [2, 111] {
        assert_eq!(
            ret(&mut s, nr::BIND, [fd, addr, n, 0, 0, 0]),
            -errno::EINVAL
        );
    }
    assert_eq!(ret(&mut s, nr::BIND, [fd, addr, 7, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::LISTEN, [fd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::ACCEPT, [fd, 0, 0, 0, 0, 0]), -errno::EAGAIN);
    let ep = ret(&mut s, nr::EPOLL_CREATE1, [0; 6]) as u64;
    assert_eq!(ret(&mut s, nr::EPOLL_CTL, [ep, 1, fd, ev, 0, 0]), 0);
    let wait = [ep, buf, 1, 0, 0, 8];
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, wait), 0);
    let a = stream(&mut s, 0);
    let b = stream(&mut s, 0o4000);
    let connect = [b, addr, 7, 0, 0, 0];
    assert_eq!(ret(&mut s, nr::CONNECT, [a, addr, 7, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, wait), 1);
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, wait), 0);
    assert_eq!(ret(&mut s, nr::CONNECT, connect), -errno::EAGAIN);
    assert_eq!(
        ret(&mut s, nr::ACCEPT4, [fd, 0, 0, 1, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::ACCEPT4, [fd, buf, 1, 0, 0, 0]),
        -errno::EFAULT
    );
    assert!(ret(&mut s, nr::ACCEPT, [fd, 0, 0, 0, 0, 0]) >= 3);
    let dup = ret(&mut s, nr::DUP, [fd, 0, 0, 0, 0, 0]) as u64;
    assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CONNECT, connect), 0);
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, wait), 1);
    assert_eq!(ret(&mut s, nr::CLOSE, [dup, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::READ, [b, buf, 1, 0, 0, 0]), 0);
    let c = stream(&mut s, 0);
    assert_eq!(ret(&mut s, nr::CONNECT, [c, addr, 7, 0, 0, 0]), -111);
}

fn openat(s: &mut Sentry<'_, SliceMemory<'_>>, path: u64, flags: u64, mode: u64) -> i64 {
    ret(s, nr::OPENAT, [AT_FDCWD, path, flags, mode, 0, 0])
}

fn read_all(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, buf: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let n = ret(s, nr::READ, [fd as u64, buf, 7, 0, 0, 0]);
        assert!(n >= 0, "read failed with {n}");
        if n == 0 {
            return out;
        }
        out.extend(s.memory().bytes(buf, n as usize).unwrap());
    }
}

fn size_of(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, statbuf: u64) -> u64 {
    assert_eq!(ret(s, nr::FSTAT, [fd as u64, statbuf, 0, 0, 0, 0]), 0);
    u64::from_le_bytes(
        s.memory()
            .bytes(statbuf + 48, 8)
            .unwrap()
            .try_into()
            .unwrap(),
    )
}

#[test]
fn a_new_file_is_written_and_read_back() {
    let mut r = Rig::new(64);
    let p = r.path("notes.txt");
    let data = r.put(b"written in the world\n");
    let buf = r.area(64);
    let st = r.area(128);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644);
    assert!(fd >= 3, "got {fd}");
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 21, 0, 0, 0]), 21);
    assert_eq!(size_of(&mut s, fd, st), 21);
    assert_eq!(ret(&mut s, nr::LSEEK, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(read_all(&mut s, fd, buf), b"written in the world\n");
    let again = openat(&mut s, p, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, again, buf), b"written in the world\n");
    // The mode the program asked for, less the world's umask.
    let mode = u32::from_le_bytes(s.memory().bytes(st + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode, 0o100644);
}

#[test]
fn an_image_file_is_copied_up_and_the_image_is_not_changed() {
    let mut r = Rig::new(64);
    let p = r.path("README.md");
    let data = r.put(b"HE");
    let buf = r.area(64);
    {
        let mut s = r.sentry();
        let fd = openat(&mut s, p, O_RDWR, 0);
        assert_eq!(
            read_all(&mut s, fd, buf),
            b"hello\n",
            "the image's bytes first"
        );
        assert_eq!(ret(&mut s, nr::PWRITE64, [fd as u64, data, 2, 0, 0, 0]), 2);
        let again = openat(&mut s, p, O_RDONLY, 0);
        assert_eq!(read_all(&mut s, again, buf), b"HEllo\n");
    }
    let img = Image::open(&r.image).unwrap();
    let e = img.find(b"README.md").unwrap().unwrap();
    assert_eq!(img.content(&e).unwrap(), b"hello\n");
}

#[test]
fn create_exclusive_truncate_and_append_follow_linux() {
    let mut r = Rig::new(64);
    let p = r.path("src/main.rs");
    let missing = r.path("nothing.txt");
    let data = r.put(b"abc");
    let buf = r.area(64);
    let st = r.area(128);
    let mut s = r.sentry();
    assert_eq!(
        openat(&mut s, p, O_CREAT | O_EXCL | O_WRONLY, 0o644),
        -errno::EEXIST
    );
    assert_eq!(openat(&mut s, missing, O_RDONLY, 0), -errno::ENOENT);
    let fd = openat(&mut s, p, O_WRONLY | O_TRUNC, 0);
    assert_eq!(size_of(&mut s, fd, st), 0, "truncated");
    let fd = openat(&mut s, p, O_WRONLY | O_APPEND, 0);
    for _ in 0..2 {
        assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 3, 0, 0, 0]), 3);
    }
    let rd = openat(&mut s, p, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, rd, buf), b"abcabc");
    assert_eq!(
        ret(&mut s, nr::WRITE, [rd as u64, data, 3, 0, 0, 0]),
        -errno::EBADF,
        "read-only"
    );
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd as u64, 2, 0, 0, 0, 0]), 0);
    assert_eq!(size_of(&mut s, fd, st), 2);
}

#[test]
fn folders_are_made_listed_and_removed() {
    let mut r = Rig::new(64);
    let dir = r.path("out");
    let file = r.path("out/a.o");
    let root = r.path("/");
    let src = r.path("src");
    let buf = r.area(4096);
    let mut s = r.sentry();
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]),
        -errno::EEXIST
    );
    let fd = openat(&mut s, file, O_CREAT | O_WRONLY, 0o644);
    assert!(fd >= 3);
    let names = list(&mut s, root, buf);
    for want in ["README.md", "src", "abs", "srclink", "out", ".", ".."] {
        assert!(names.contains(&want.to_string()), "{want} in {names:?}");
    }
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, dir, AT_REMOVEDIR, 0, 0, 0]),
        -errno::ENOTEMPTY
    );
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, dir, 0, 0, 0, 0]),
        -errno::EISDIR
    );
    assert_eq!(
        ret(
            &mut s,
            nr::UNLINKAT,
            [AT_FDCWD, file, AT_REMOVEDIR, 0, 0, 0]
        ),
        -errno::ENOTDIR
    );
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, file, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, dir, AT_REMOVEDIR, 0, 0, 0]),
        0
    );
    assert!(!list(&mut s, root, buf).contains(&"out".to_string()));
    // An image file removed is gone from its folder's listing.
    let main = list(&mut s, src, buf);
    assert!(main.contains(&"main.rs".to_string()));
}

fn list(s: &mut Sentry<'_, SliceMemory<'_>>, path: u64, buf: u64) -> Vec<String> {
    let fd = openat(s, path, O_DIRECTORY, 0) as u64;
    let mut names = Vec::new();
    loop {
        // A small buffer, so the listing resumes across calls.
        let n = ret(s, nr::GETDENTS64, [fd, buf, 64, 0, 0, 0]);
        assert!(n >= 0, "getdents gave {n}");
        if n == 0 {
            break;
        }
        let data = s.memory().bytes(buf, n as usize).unwrap().to_vec();
        let mut i = 0;
        while i < data.len() {
            let reclen = u16::from_le_bytes([data[i + 16], data[i + 17]]) as usize;
            let name = &data[i + 19..i + reclen];
            let end = name.iter().position(|&b| b == 0).unwrap();
            names.push(String::from_utf8_lossy(&name[..end]).into_owned());
            i += reclen;
        }
    }
    ret(s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]);
    names
}

#[test]
fn writing_a_renamed_open_file_follows_the_file_even_when_the_old_name_is_reused() {
    let mut r = Rig::new(64);
    let old = r.path("dep-graph.part.bin");
    let new = r.path("dep-graph.bin");
    let data = r.put(b"graph");
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = openat(&mut s, old, O_CREAT | O_RDWR, 0o644);
    assert!(fd >= 3);
    assert_eq!(
        ret(&mut s, nr::RENAMEAT, [AT_FDCWD, old, AT_FDCWD, new, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 2, 0, 0, 0]), 2);
    let reused = openat(&mut s, old, O_CREAT | O_RDWR, 0o644);
    assert!(reused >= 3);
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data + 2, 3, 0, 0, 0]), 3);
    let reader = openat(&mut s, new, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, reader, buf), b"graph");
    assert_eq!(read_all(&mut s, reused, buf), b"");
}

#[test]
fn renaming_a_session_folder_moves_its_open_children_after_success_only() {
    let mut r = Rig::new(64);
    let old = r.path("s");
    let new = r.path("session-final");
    let child = r.path("s/graph");
    let moved = r.path("session-final/graph");
    let other = r.path("src/main.rs");
    let data = r.put(b"12");
    let buf = r.area(64);
    let mut s = r.sentry();
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, old, 0o755, 0, 0, 0]), 0);
    let fd = openat(&mut s, child, O_CREAT | O_RDWR, 0o644);
    let sibling = openat(&mut s, other, O_RDONLY, 0);
    assert_eq!(
        ret(&mut s, nr::RENAMEAT, [AT_FDCWD, old, AT_FDCWD, other, 0, 0]),
        -errno::ENOTDIR
    );
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 1, 0, 0, 0]), 1);
    assert_eq!(
        ret(&mut s, nr::RENAMEAT, [AT_FDCWD, old, AT_FDCWD, new, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data + 1, 1, 0, 0, 0]), 1);
    let reader = openat(&mut s, moved, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, reader, buf), b"12");
    assert_eq!(read_all(&mut s, sibling, buf), b"fn main() {}\n");
}

#[test]
fn rename_moves_a_file_and_noreplace_refuses_an_existing_one() {
    let mut r = Rig::new(64);
    let a = r.path("a.txt");
    let b = r.path("src/b.txt");
    let readme = r.path("README.md");
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = openat(&mut s, a, O_CREAT | O_WRONLY, 0o644);
    assert!(fd >= 3);
    assert_eq!(
        ret(&mut s, nr::RENAMEAT, [AT_FDCWD, a, AT_FDCWD, b, 0, 0]),
        0
    );
    assert_eq!(openat(&mut s, a, O_RDONLY, 0), -errno::ENOENT);
    assert!(openat(&mut s, b, O_RDONLY, 0) >= 3);
    assert_eq!(
        ret(&mut s, nr::RENAMEAT2, [AT_FDCWD, b, AT_FDCWD, readme, 1, 0]),
        -errno::EEXIST
    );
    assert_eq!(
        ret(&mut s, nr::RENAMEAT2, [AT_FDCWD, b, AT_FDCWD, readme, 0, 0]),
        0
    );
    let fd = openat(&mut s, readme, O_RDONLY, 0);
    assert_eq!(
        read_all(&mut s, fd, buf),
        b"",
        "the new file replaced the image's"
    );
}

#[test]
fn symlinks_are_made_read_and_followed_from_the_worlds_root() {
    let mut r = Rig::new(64);
    let link = r.path("mine");
    let target = r.path("src/main.rs");
    let abs = r.path("abs");
    let through = r.path("srclink/main.rs");
    let buf = r.area(64);
    let mut s = r.sentry();
    assert_eq!(
        ret(&mut s, nr::SYMLINKAT, [target, AT_FDCWD, link, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, link, buf, 64, 0, 0]),
        11
    );
    assert_eq!(s.memory().bytes(buf, 11).unwrap(), b"src/main.rs");
    for p in [link, abs, through] {
        let fd = openat(&mut s, p, O_RDONLY, 0);
        assert!(fd >= 3, "got {fd}");
        assert_eq!(read_all(&mut s, fd, buf), b"fn main() {}\n");
    }
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, target, buf, 64, 0, 0]),
        -errno::EINVAL
    );
}

#[test]
fn a_write_past_the_budget_asks_for_a_spill_and_changes_nothing() {
    let mut r = Rig::new(2);
    let p = r.path("big");
    let data = r.area(PAGE);
    let st = r.area(128);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_WRONLY, 0o644) as u64;
    let mut spills = 0;
    for _ in 0..4 {
        loop {
            match s.syscall(nr::WRITE, [fd, data, PAGE as u64, 0, 0, 0]) {
                Step::Spill { first, count } => {
                    spills += 1;
                    // The host's part: the pages go to the file, and are recorded as spilled.
                    assert_eq!(ret(&mut s, nr::FSTAT, [fd, st, 0, 0, 0, 0]), 0);
                    s.with_layer_memory(|mem, image| {
                        Layer::reopen(mem, image, 2)
                            .unwrap()
                            .spilled(first, count)
                            .unwrap();
                    });
                }
                Step::Return(n) => {
                    assert_eq!(n, PAGE as i64);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
    }
    assert!(spills >= 1, "the budget of two pages asked for a spill");
    assert_eq!(
        size_of(&mut s, fd as i64, st),
        4 * PAGE as u64,
        "every page written once"
    );
}

/// The vector `[(base, len)…]` as `struct iovec`s in the program's memory.
fn iovec(r: &mut Rig, pieces: &[(u64, u64)]) -> u64 {
    let bytes: Vec<u8> = pieces
        .iter()
        .flat_map(|(base, len)| base.to_le_bytes().into_iter().chain(len.to_le_bytes()))
        .collect();
    r.put(&bytes)
}

#[test]
fn writev_writes_its_pieces_in_order_and_moves_the_offset_once() {
    let mut r = Rig::new(64);
    let p = r.path("log.txt");
    let (a, b) = (r.put(b"abc"), r.put(b"defg"));
    let iov = iovec(&mut r, &[(a, 3), (b, 0), (b, 4)]);
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644);
    assert_eq!(ret(&mut s, nr::WRITEV, [fd as u64, iov, 3, 0, 0, 0]), 7);
    assert_eq!(ret(&mut s, nr::WRITEV, [fd as u64, iov, 1, 0, 0, 0]), 3);
    assert_eq!(
        ret(&mut s, nr::LSEEK, [fd as u64, 0, 1, 0, 0, 0]),
        10,
        "the offset"
    );
    assert_eq!(ret(&mut s, nr::LSEEK, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(read_all(&mut s, fd, buf), b"abcdefgabc");
}

#[test]
fn pwritev_writes_at_its_offset_and_leaves_the_file_offset() {
    let mut r = Rig::new(64);
    let p = r.path("README.md");
    let (a, b) = (r.put(b"HE"), r.put(b"LL"));
    let iov = iovec(&mut r, &[(a, 2), (b, 2)]);
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_RDWR, 0);
    assert_eq!(ret(&mut s, nr::PWRITEV, [fd as u64, iov, 2, 0, 0, 0]), 4);
    assert_eq!(
        ret(&mut s, nr::LSEEK, [fd as u64, 0, 1, 0, 0, 0]),
        0,
        "unmoved"
    );
    assert_eq!(read_all(&mut s, fd, buf), b"HELLo\n");
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [fd as u64, iov, 1, 6, 0, 0]),
        2,
        "past the end"
    );
    let again = openat(&mut s, p, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, again, buf), b"HELLo\nHE");
}

#[test]
fn an_appending_writev_goes_to_the_end() {
    let mut r = Rig::new(64);
    let p = r.path("README.md");
    let a = r.put(b"!!");
    let iov = iovec(&mut r, &[(a, 2)]);
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_WRONLY | O_APPEND, 0);
    assert_eq!(ret(&mut s, nr::WRITEV, [fd as u64, iov, 1, 0, 0, 0]), 2);
    let rd = openat(&mut s, p, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, rd, buf), b"hello\n!!");
}

#[test]
fn a_vector_write_refuses_what_linux_refuses() {
    let mut r = Rig::new(64);
    let p = r.path("x");
    let a = r.put(b"x");
    let iov = iovec(&mut r, &[(a, 1)]);
    let bad = iovec(&mut r, &[(a, 1), (0x10, 4)]);
    let ro = r.path("README.md");
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(
        ret(&mut s, nr::WRITEV, [fd, iov, 1025, 0, 0, 0]),
        -errno::EINVAL,
        "UIO_MAXIOV"
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [fd, iov, 1, -1i64 as u64, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [fd, bad, 2, 0, 0, 0]),
        1,
        "the bytes before a fault"
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [fd, 0x10, 1, 0, 0, 0]),
        -errno::EFAULT
    );
    let rd = openat(&mut s, ro, O_RDONLY, 0) as u64;
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [rd, iov, 1, 0, 0, 0]),
        -errno::EBADF,
        "read-only"
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [40, iov, 1, 0, 0, 0]),
        -errno::EBADF,
        "not open"
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [1, iov, 1, 0, 0, 0]),
        -errno::ESPIPE,
        "a stream"
    );
}

#[test]
fn a_vector_write_past_the_budget_spills_or_is_short_and_writes_each_byte_once() {
    let mut r = Rig::new(2);
    let p = r.path("big");
    let data = r.area(PAGE);
    let iov = iovec(&mut r, &[(data, PAGE as u64), (data, PAGE as u64)]);
    let st = r.area(128);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_WRONLY, 0o644) as u64;
    let (mut spills, mut short, mut total) = (0, 0, 0i64);
    while total < 4 * PAGE as i64 {
        match s.syscall(nr::WRITEV, [fd, iov, 2, 0, 0, 0]) {
            Step::Spill { first, count } => {
                spills += 1;
                s.with_layer_memory(|mem, image| {
                    Layer::reopen(mem, image, 2)
                        .unwrap()
                        .spilled(first, count)
                        .unwrap();
                });
            }
            Step::Return(n) => {
                assert!(n == PAGE as i64 || n == 2 * PAGE as i64, "got {n}");
                short += i32::from(n == PAGE as i64);
                total += n;
            }
            other => panic!("{other:?}"),
        }
    }
    assert!(spills >= 1, "the budget of two pages asked for a spill");
    assert!(
        short >= 1,
        "a spill after the first piece made the write short"
    );
    assert_eq!(
        size_of(&mut s, fd as i64, st),
        total as u64,
        "every byte written once"
    );
}

#[test]
fn a_sealed_world_refuses_pwritev() {
    let mut r = Rig::new(64);
    let p = r.path("README.md");
    let a = r.put(b"x");
    let iov = iovec(&mut r, &[(a, 1)]);
    let mut s = r.sealed();
    let fd = openat(&mut s, p, O_RDONLY, 0) as u64;
    assert_eq!(
        ret(&mut s, nr::PWRITEV, [fd, iov, 1, 0, 0, 0]),
        -errno::EBADF
    );
}

#[test]
fn a_large_write_is_short_and_the_rest_follows() {
    let mut r = Rig::new(512);
    let p = r.path("big");
    let max = belljar_linux::MAX_WRITE;
    let data = r.area(max + PAGE);
    let st = r.area(128);
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_WRONLY, 0o644) as u64;
    // Ask for more than one write takes: the answer is MAX_WRITE, a short write, never an error.
    let n = ret(&mut s, nr::WRITE, [fd, data, (max + PAGE) as u64, 0, 0, 0]);
    assert_eq!(n, max as i64);
    let n = ret(&mut s, nr::WRITE, [fd, data, PAGE as u64, 0, 0, 0]);
    assert_eq!(n, PAGE as i64, "the rest follows");
    assert_eq!(size_of(&mut s, fd as i64, st), (max + PAGE) as u64);
}

#[test]
fn the_layer_holds_what_the_program_did() {
    let mut r = Rig::new(64);
    let p = r.path("out.txt");
    let data = r.put(b"result");
    let readme = r.path("README.md");
    {
        let mut s = r.sentry();
        let fd = openat(&mut s, p, O_CREAT | O_WRONLY, 0o640);
        assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 6, 0, 0, 0]), 6);
        assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, readme, 0, 0, 0, 0]), 0);
    }
    let img = Image::open(&r.image).unwrap();
    let view = LayerView::open(&r.layer, &img).unwrap();
    view.verify().unwrap();
    let mut changes = Vec::new();
    view.changes(&mut |path, c| changes.push((path.to_vec(), format!("{c:?}"))))
        .unwrap();
    changes.sort();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert_eq!(changes[0].0, b"README.md");
    assert_eq!(changes[0].1, "Removed");
    assert_eq!(changes[1].0, b"out.txt");
    assert!(
        changes[1].1.contains("size: 6") && changes[1].1.contains("mode: 416"),
        "{changes:?}"
    );
}

#[test]
fn a_sealed_world_refuses_every_change_and_reads_links() {
    let mut r = Rig::new(64);
    let dir = r.path("out");
    let abs = r.path("abs");
    let up = r.path("../README.md");
    let buf = r.area(64);
    let st = r.area(128);
    let empty = r.path("");
    let mut s = r.sealed();
    for call in [
        nr::MKDIRAT,
        nr::UNLINKAT,
        nr::SYMLINKAT,
        nr::RENAMEAT,
        nr::FCHMODAT,
    ] {
        assert_eq!(
            ret(&mut s, call, [AT_FDCWD, dir, 0, 0, 0, 0]),
            -errno::EROFS
        );
    }
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, abs, buf, 64, 0, 0]),
        12
    );
    assert_eq!(s.memory().bytes(buf, 12).unwrap(), b"/src/main.rs");
    // An absolute target is followed from the world's root, and `..` at the root stays there.
    let fd = openat(&mut s, abs, O_RDONLY, 0);
    assert!(fd >= 3, "got {fd}");
    assert_eq!(read_all(&mut s, fd, buf), b"fn main() {}\n");
    let fd = openat(&mut s, up, O_RDONLY, 0);
    assert!(fd >= 3, "got {fd}");
    // glibc's fstat: `newfstatat(fd, "", buf, AT_EMPTY_PATH)`.
    assert_eq!(
        ret(
            &mut s,
            nr::NEWFSTATAT,
            [fd as u64, empty, st, AT_EMPTY_PATH, 0, 0]
        ),
        0
    );
    let size = u64::from_le_bytes(s.memory().bytes(st + 48, 8).unwrap().try_into().unwrap());
    assert_eq!(size, 6);
    assert_eq!(ret(&mut s, nr::PREAD64, [fd as u64, buf, 3, 2, 0, 0]), 3);
    assert_eq!(s.memory().bytes(buf, 3).unwrap(), b"llo");
    assert_eq!(
        ret(&mut s, nr::PWRITE64, [fd as u64, buf, 3, 0, 0, 0]),
        -errno::EBADF
    );
}

/// Random file calls on a world with a layer, with paths made of names the tree has, `.`, `..`,
/// links and random bytes: no panic, every answer is a result or an errno, only the calls the
/// host serves are forwarded, and a spill request names pages the layer holds.
#[test]
fn random_calls_on_a_layer_are_answered_without_a_panic() {
    use belljar_testkit::image::Cases;
    const PIECES: [&str; 12] = [
        "README.md",
        "src",
        "main.rs",
        "abs",
        "srclink",
        "new",
        "d",
        ".",
        "..",
        "",
        "/",
        "x\u{1}",
    ];
    let calls = [
        nr::OPENAT,
        nr::CLOSE,
        nr::READ,
        nr::WRITE,
        nr::PREAD64,
        nr::PWRITE64,
        nr::PWRITEV,
        nr::LSEEK,
        nr::GETDENTS64,
        nr::FSTAT,
        nr::NEWFSTATAT,
        nr::MKDIRAT,
        nr::UNLINKAT,
        nr::RENAMEAT,
        nr::RENAMEAT2,
        nr::SYMLINKAT,
        nr::READLINKAT,
        nr::FTRUNCATE,
        nr::FCHMOD,
        nr::FCHMODAT,
        nr::UTIMENSAT,
        nr::FSYNC,
        nr::FDATASYNC,
        999,
    ];
    for seed in 0..30u64 {
        let mut cases = Cases::new(seed);
        let mut r = Rig::new(8);
        let mut paths = Vec::new();
        for _ in 0..32 {
            let mut p = String::new();
            if cases.below(3) == 0 {
                p.push('/');
            }
            for i in 0..=cases.below(4) {
                if i > 0 {
                    p.push('/');
                }
                p.push_str(PIECES[cases.below(PIECES.len() as u64) as usize]);
            }
            paths.push(r.path(&p));
        }
        let buf = r.area(64 << 10);
        let mut s = r.sentry();
        let (mut answered, mut spills) = (0u32, 0u32);
        for _ in 0..1_500 {
            let call = calls[cases.below(calls.len() as u64) as usize];
            let mut args = [0u64; 6];
            for a in args.iter_mut() {
                *a = match cases.below(6) {
                    0 => paths[cases.below(paths.len() as u64) as usize],
                    1 => cases.below(12),
                    2 => AT_FDCWD,
                    3 => buf + cases.below(32 << 10),
                    4 => [
                        O_CREAT | O_WRONLY,
                        O_RDWR | O_TRUNC,
                        O_DIRECTORY,
                        AT_REMOVEDIR,
                        AT_EMPTY_PATH,
                        O_CREAT | O_EXCL | O_APPEND,
                    ][cases.below(6) as usize],
                    _ => cases.number(),
                };
            }
            // Most calls get the shape they expect, so they reach the layer: a folder descriptor
            // (or the current folder) and a path for the path calls, a small descriptor otherwise.
            if cases.below(4) != 0 {
                let path_call = matches!(
                    call,
                    nr::OPENAT
                        | nr::NEWFSTATAT
                        | nr::MKDIRAT
                        | nr::UNLINKAT
                        | nr::RENAMEAT
                        | nr::RENAMEAT2
                        | nr::READLINKAT
                        | nr::FCHMODAT
                        | nr::UTIMENSAT
                );
                if call == nr::SYMLINKAT {
                    args[0] = paths[cases.below(paths.len() as u64) as usize];
                    args[1] = AT_FDCWD;
                    args[2] = paths[cases.below(paths.len() as u64) as usize];
                } else if path_call {
                    args[0] = if cases.below(3) == 0 {
                        3 + cases.below(6)
                    } else {
                        AT_FDCWD
                    };
                    args[1] = paths[cases.below(paths.len() as u64) as usize];
                    if matches!(call, nr::RENAMEAT | nr::RENAMEAT2) {
                        args[2] = AT_FDCWD;
                        args[3] = paths[cases.below(paths.len() as u64) as usize];
                        args[4] = cases.below(2);
                    }
                    if call == nr::READLINKAT {
                        args[2] = buf;
                        args[3] = cases.below(256);
                    }
                    if call == nr::NEWFSTATAT {
                        args[2] = buf;
                    }
                } else {
                    args[0] = 3 + cases.below(6);
                    if matches!(
                        call,
                        nr::READ
                            | nr::WRITE
                            | nr::PREAD64
                            | nr::PWRITE64
                            | nr::PWRITEV
                            | nr::GETDENTS64
                            | nr::FSTAT
                    ) {
                        args[1] = buf + cases.below(16 << 10);
                    }
                    if call == nr::FTRUNCATE {
                        args[1] = cases.below(4 * PAGE as u64);
                    }
                }
            }
            // A length a write or a read takes: mostly small, sometimes past a page.
            if matches!(call, nr::READ | nr::WRITE | nr::PREAD64 | nr::PWRITE64) {
                args[2] = cases.below(3 * PAGE as u64);
                args[3] = cases.below(8 * PAGE as u64);
            }
            match s.syscall(call, args) {
                Step::Return(v) => {
                    assert!(
                        v >= 0 || (-v) <= 133,
                        "seed {seed}: call {call} returned {v}, not a result or an errno"
                    );
                    answered += u32::from(v >= 0);
                }
                Step::Forward { nr: forwarded, .. } => assert!(
                    matches!(forwarded, nr::WRITE | nr::READ | 999),
                    "seed {seed}: forwarded {forwarded}"
                ),
                Step::Spill { count, .. } => {
                    assert!(count > 0, "seed {seed}: a spill of no pages");
                    spills += 1;
                }
                // A thread call the host carries out.
                Step::Block(_)
                | Step::Start(_)
                | Step::Wait(_)
                | Step::Wake(_)
                | Step::Sleep(_)
                | Step::ExitThread(_)
                | Step::ExitProcess(_)
                | Step::Stop(_) => {}
                // A random path that names a program replaces the one running.
                Step::Exec(_) => {}
                Step::ExecFailed => panic!("seed {seed}: an execve failed past its checks"),
                Step::BlockLinks { .. } => {
                    panic!("seed {seed}: a world with no port waited on a link")
                }
            }
        }
        eprintln!("seed {seed}: {answered} calls succeeded, {spills} spill requests");
        assert!(
            answered >= 10,
            "seed {seed}: only {answered} calls succeeded"
        );
    }
}

/// A read whose count runs past the program's memory is answered from the file's size: the bytes
/// the file still has fit, so it is not `EFAULT`.
#[test]
fn a_read_past_the_programs_memory_gives_the_bytes_the_file_has() {
    let mut r = Rig::new(64);
    let p = r.path("new.txt");
    let data = r.put(b"hello");
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [fd, data, 5, 0, 0, 0]), 5);
    let near_end = PROGRAM_BASE + PROGRAM_SIZE as u64 - 16;
    assert_eq!(
        ret(&mut s, nr::PREAD64, [fd, near_end, 1 << 40, 0, 0, 0]),
        5
    );
    assert_eq!(s.memory().bytes(near_end, 5), Some(&b"hello"[..]));
    // Past the end of the file, nothing is read and nothing faults.
    assert_eq!(
        ret(&mut s, nr::PREAD64, [fd, near_end, 1 << 40, 5, 0, 0]),
        0
    );
    // A buffer that cannot hold the bytes the file has is EFAULT.
    let last = PROGRAM_BASE + PROGRAM_SIZE as u64 - 2;
    assert_eq!(
        ret(&mut s, nr::PREAD64, [fd, last, 1 << 40, 0, 0, 0]),
        -errno::EFAULT
    );
}

/// After a change, a mapping of a file is a copy read through the layer.
#[test]
fn a_mapping_after_a_change_is_a_copy_through_the_layer() {
    let mut r = Rig::new(64);
    let p = r.path("new.txt");
    let data = r.put(b"through the layer");
    let mut s = r.sentry();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [fd, data, 17, 0, 0, 0]), 17);
    // The rig's program memory has no arena: a copy needs one.
    assert_eq!(ret(&mut s, nr::MMAP, [0, 17, 1, 2, fd, 0]), -errno::ENOMEM);
    let mut r = Rig::new(64);
    let p = r.path("new.txt");
    let data = r.put(b"through the layer");
    let mut s = r.sentry_with_arena();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [fd, data, 17, 0, 0, 0]), 17);
    let addr = ret(&mut s, nr::MMAP, [0, 17, 1, 2, fd, 0]);
    assert!(addr > 0, "mmap gave {addr}");
    assert_eq!(
        s.memory().bytes(addr as u64, 17),
        Some(&b"through the layer"[..])
    );
}

/// After a change to another file, a read-only mapping of a large file the layer has not written
/// is its bytes in the image, with no copy, for a descriptor opened before the change and one
/// opened after; once the file is written, a mapping is a copy that shows the write.
#[test]
fn a_mapping_of_a_file_the_layer_has_not_written_is_the_image_after_a_change() {
    const PROT_READ: u64 = 1;
    const MAP_PRIVATE: u64 = 2;
    let big: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
    let mut t = tree();
    t.file(b"big.so", &big);
    let mut r = Rig::of(&t, 64);
    let image = r.image.clone();
    let in_image =
        |addr: i64| (IMAGE_BASE..IMAGE_BASE + image.len() as u64).contains(&(addr as u64));
    let new = r.path("new.txt");
    let lib = r.path("big.so");
    let byte = r.put(b"!");
    let mut s = r.sentry_with_arena();
    let before = openat(&mut s, lib, O_RDONLY, 0) as u64;
    let w = openat(&mut s, new, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [w, byte, 1, 0, 0, 0]), 1);
    let after = openat(&mut s, lib, O_RDONLY, 0) as u64;
    for fd in [before, after] {
        let addr = ret(&mut s, nr::MMAP, [0, 40_000, PROT_READ, MAP_PRIVATE, fd, 0]);
        assert!(
            in_image(addr),
            "fd {fd}: no copy, the image's address, got {addr:#x}"
        );
        assert_eq!(s.memory().bytes(addr as u64, 40_000), Some(&big[..]));
    }
    // Written: the mapping is a copy, through the layer.
    let rw = openat(&mut s, lib, O_RDWR, 0) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [rw, byte, 1, 0, 0, 0]), 1);
    let addr = ret(
        &mut s,
        nr::MMAP,
        [0, 40_000, PROT_READ, MAP_PRIVATE, after, 0],
    );
    assert!(addr > 0 && !in_image(addr), "a copy, got {addr:#x}");
    let mapped = s.memory().bytes(addr as u64, 40_000).unwrap();
    assert_eq!(mapped[0], b'!');
    assert_eq!(&mapped[1..], &big[1..]);
}

const PROT_RW: u64 = 3;
const MAP_SHARED: u64 = 1;

/// A shared writable mapping of a file the program opened to write: its writes reach the file at
/// `munmap`, as Go's linker writes its output, and the next mapping of the file shows them, up to
/// the file's size and no further.
#[test]
fn a_shared_writable_mapping_is_written_back_at_munmap() {
    let mut r = Rig::new(256);
    let p = r.path("out.bin");
    let buf = r.area(64);
    let mut s = r.sentry_with_arena();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR | O_TRUNC, 0o755) as u64;
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd, 10_000, 0, 0, 0, 0]), 0);
    let addr = ret(&mut s, nr::MMAP, [0, 10_000, PROT_RW, MAP_SHARED, fd, 0]) as u64;
    s.memory_mut()
        .bytes_mut(addr, 4)
        .unwrap()
        .copy_from_slice(b"\x7fELF");
    s.memory_mut()
        .bytes_mut(addr + 9_996, 4)
        .unwrap()
        .copy_from_slice(b"tail");
    // Past the file's size, within the last page: kept by no file, as on Linux.
    s.memory_mut()
        .bytes_mut(addr + 10_000, 4)
        .unwrap()
        .copy_from_slice(b"lost");
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr, 10_000, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::PREAD64, [fd, buf, 4, 0, 0, 0]), 4);
    assert_eq!(s.memory().bytes(buf, 4), Some(&b"\x7fELF"[..]));
    assert_eq!(ret(&mut s, nr::PREAD64, [fd, buf, 64, 9_996, 0, 0]), 4);
    assert_eq!(s.memory().bytes(buf, 4), Some(&b"tail"[..]));
    // Mapped again larger, as Go's linker does: the bytes written before are there.
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd, 20_000, 0, 0, 0, 0]), 0);
    let again = ret(&mut s, nr::MMAP, [0, 20_000, PROT_RW, MAP_SHARED, fd, 0]) as u64;
    assert_eq!(s.memory().bytes(again, 4), Some(&b"\x7fELF"[..]));
    assert_eq!(s.memory().bytes(again + 10_000, 4), Some(&[0u8; 4][..]));
}

/// `msync` writes back and keeps the mapping; a write after it reaches the file at `munmap`. The
/// descriptor may be closed while the mapping lives. Without a mapping, `msync` of mapped memory
/// is 0, and of memory nothing maps `ENOMEM`.
#[test]
fn msync_writes_back_and_a_closed_descriptor_keeps_the_mapping() {
    let mut r = Rig::new(256);
    let p = r.path("out.bin");
    let buf = r.area(64);
    let mut s = r.sentry_with_arena();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd, 4096, 0, 0, 0, 0]), 0);
    let addr = ret(&mut s, nr::MMAP, [0, 4096, PROT_RW, MAP_SHARED, fd, 0]) as u64;
    assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
    s.memory_mut()
        .bytes_mut(addr, 3)
        .unwrap()
        .copy_from_slice(b"one");
    assert_eq!(ret(&mut s, nr::MSYNC, [addr, 4096, 4, 0, 0, 0]), 0);
    let read = openat(&mut s, p, O_RDONLY, 0) as u64;
    assert_eq!(ret(&mut s, nr::PREAD64, [read, buf, 3, 0, 0, 0]), 3);
    assert_eq!(s.memory().bytes(buf, 3), Some(&b"one"[..]));
    s.memory_mut()
        .bytes_mut(addr, 3)
        .unwrap()
        .copy_from_slice(b"two");
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr, 4096, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::PREAD64, [read, buf, 3, 0, 0, 0]), 3);
    assert_eq!(s.memory().bytes(buf, 3), Some(&b"two"[..]));
    // No mapping left: msync answers for the memory alone.
    assert_eq!(
        ret(&mut s, nr::MSYNC, [addr, 4096, 4, 0, 0, 0]),
        -errno::ENOMEM
    );
    assert_eq!(
        ret(&mut s, nr::MSYNC, [addr + 1, 4096, 4, 0, 0, 0]),
        -errno::EINVAL
    );
}

/// A part of a mapping unmapped is written back and leaves; the rest stays shared, and a cut in
/// the middle leaves two. A file opened to read alone has no shared writable mapping.
#[test]
fn a_part_unmapped_is_written_back_and_the_rest_stays_shared() {
    let mut r = Rig::new(256);
    let p = r.path("out.bin");
    let buf = r.area(64);
    let mut s = r.sentry_with_arena();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd, 4 * 4096, 0, 0, 0, 0]), 0);
    let addr = ret(&mut s, nr::MMAP, [0, 4 * 4096, PROT_RW, MAP_SHARED, fd, 0]) as u64;
    for i in 0..4u64 {
        s.memory_mut().bytes_mut(addr + i * 4096, 1).unwrap()[0] = b'a' + i as u8;
    }
    // The second page goes: it is written, the first, third and fourth stay mapped.
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr + 4096, 4096, 0, 0, 0, 0]), 0);
    let byte = |s: &mut Sentry<'_, SliceMemory<'_>>, at: u64| {
        assert_eq!(ret(s, nr::PREAD64, [fd, buf, 1, at, 0, 0]), 1);
        s.memory().bytes(buf, 1).unwrap()[0]
    };
    assert_eq!(byte(&mut s, 4096), b'b');
    assert_eq!(byte(&mut s, 0), 0, "not written back yet");
    s.memory_mut().bytes_mut(addr + 3 * 4096, 1).unwrap()[0] = b'z';
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr, 4 * 4096, 0, 0, 0, 0]), 0);
    assert_eq!(
        [byte(&mut s, 0), byte(&mut s, 8192), byte(&mut s, 12288)],
        [b'a', b'c', b'z']
    );
    let ro = openat(&mut s, p, O_RDONLY, 0) as u64;
    assert_eq!(
        ret(&mut s, nr::MMAP, [0, 4096, PROT_RW, MAP_SHARED, ro, 0]),
        -errno::EACCES
    );
}

/// A write-back past the layer's budget asks for a spill and changes no entry: `munmap` made again
/// once the host has spilled writes the mapping and ends it.
#[test]
fn a_write_back_past_the_budget_spills_and_munmap_is_made_again() {
    let mut r = Rig::new(2);
    let p = r.path("out.bin");
    let buf = r.area(64);
    let mut s = r.sentry_with_arena();
    let fd = openat(&mut s, p, O_CREAT | O_RDWR, 0o644) as u64;
    let len = PAGE as u64;
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd, 4 * len, 0, 0, 0, 0]), 0);
    let mut spills = 0;
    for i in 0..4u64 {
        let addr = ret(&mut s, nr::MMAP, [0, len, PROT_RW, MAP_SHARED, fd, i * len]) as u64;
        s.memory_mut()
            .bytes_mut(addr, len as usize)
            .unwrap()
            .fill(b'a' + i as u8);
        loop {
            match s.syscall(nr::MUNMAP, [addr, len, 0, 0, 0, 0]) {
                Step::Spill { first, count } => {
                    spills += 1;
                    // Nothing ended: the mapping's bytes are still the program's.
                    assert_eq!(s.memory().bytes(addr, 1), Some(&[b'a' + i as u8][..]));
                    s.with_layer_memory(|mem, image| {
                        Layer::reopen(mem, image, 2)
                            .unwrap()
                            .spilled(first, count)
                            .unwrap();
                    });
                }
                Step::Return(0) => break,
                other => panic!("{other:?}"),
            }
        }
    }
    assert!(spills >= 1, "the budget of two pages asked for a spill");
    for i in 0..4u64 {
        assert_eq!(
            ret(&mut s, nr::PREAD64, [fd, buf, 1, i * len + len - 1, 0, 0]),
            1
        );
        assert_eq!(s.memory().bytes(buf, 1), Some(&[b'a' + i as u8][..]));
    }
}

#[test]
fn a_read_only_path_refuses_every_change_under_it_and_the_rest_of_the_layer_takes_them() {
    let mut list = [0u8; belljar_linux::read_only::MAX];
    belljar_linux::read_only::encode([&b"/src"[..]], &mut list).unwrap();
    let mut r = Rig::new(64);
    let main = r.path("src/main.rs");
    let through_link = r.path("srclink/main.rs");
    let new = r.path("src/new.txt");
    let folder = r.path("src");
    let readme = r.path("README.md");
    let moved = r.path("moved.rs");
    let inside = r.path("src/x");
    let beside = r.path("srcfile");
    let target = r.path("/README.md");
    let st = r.area(128);
    let mut s = r.sentry().with_read_only(&list);
    assert!(openat(&mut s, main, O_RDONLY, 0) >= 3, "reads go on");
    for flags in [O_WRONLY, O_RDWR, O_WRONLY | O_TRUNC, O_RDWR | O_APPEND] {
        assert_eq!(
            openat(&mut s, main, flags, 0),
            -errno::EROFS,
            "flags {flags:o}"
        );
    }
    assert_eq!(
        openat(&mut s, through_link, O_WRONLY, 0),
        -errno::EROFS,
        "found through a link"
    );
    assert_eq!(
        openat(&mut s, new, O_CREAT | O_WRONLY, 0o644),
        -errno::EROFS
    );
    let calls = [
        (nr::MKDIRAT, [AT_FDCWD, new, 0o755, 0, 0, 0]),
        (nr::UNLINKAT, [AT_FDCWD, main, 0, 0, 0, 0]),
        (nr::RENAMEAT, [AT_FDCWD, main, AT_FDCWD, moved, 0, 0]),
        (nr::RENAMEAT, [AT_FDCWD, readme, AT_FDCWD, inside, 0, 0]),
        (nr::SYMLINKAT, [target, AT_FDCWD, inside, 0, 0, 0]),
        (nr::FCHMODAT, [AT_FDCWD, main, 0o600, 0, 0, 0]),
        (nr::UTIMENSAT, [AT_FDCWD, main, 0, 0, 0, 0]),
        (nr::FACCESSAT, [AT_FDCWD, main, 2, 0, 0, 0]),
    ];
    for (call, args) in calls {
        assert_eq!(ret(&mut s, call, args), -errno::EROFS, "call {call}");
    }
    assert_eq!(ret(&mut s, nr::STATFS, [folder, st, 0, 0, 0, 0]), 0);
    let flags = |s: &Sentry<'_, SliceMemory<'_>>| {
        u64::from_le_bytes(s.memory().bytes(st + 80, 8).unwrap().try_into().unwrap())
    };
    assert_eq!(flags(&s), 1, "ST_RDONLY under the path");
    assert_eq!(ret(&mut s, nr::STATFS, [readme, st, 0, 0, 0, 0]), 0);
    assert_eq!(flags(&s), 0, "and not beside it");
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, readme, 2, 0, 0, 0]),
        0
    );
    assert!(
        openat(&mut s, beside, O_CREAT | O_WRONLY, 0o644) >= 3,
        "a name that only starts so"
    );
    assert!(openat(&mut s, readme, O_WRONLY | O_TRUNC, 0) >= 3);
    assert_eq!(
        ret(
            &mut s,
            nr::RENAMEAT,
            [AT_FDCWD, readme, AT_FDCWD, moved, 0, 0]
        ),
        0
    );
}

const AT_SYMLINK_FOLLOW: u64 = 0x400;

/// `linkat` makes the new name a copy (ADR rncn): a file of the image or of the layer comes back
/// with its bytes and mode, a symlink linked as itself stays a symlink, and a folder, a name
/// taken and a missing file are refused as Linux refuses them.
#[test]
fn a_link_is_a_copy_of_what_the_old_name_names() {
    let mut r = Rig::new(1024);
    let (readme, copy, abs, abs_copy, src, src_copy, missing, followed) = (
        r.path("/README.md"),
        r.path("/README.copy"),
        r.path("/abs"),
        r.path("/abs.copy"),
        r.path("/src"),
        r.path("/src.copy"),
        r.path("/missing"),
        r.path("/main.copy"),
    );
    let (buf, linkbuf) = (r.area(64), r.area(64));
    let mut s = r.sentry();
    let link = |s: &mut Sentry<'_, SliceMemory<'_>>, old: u64, new: u64, flags: u64| {
        ret(s, nr::LINKAT, [AT_FDCWD, old, AT_FDCWD, new, flags, 0])
    };
    assert_eq!(link(&mut s, readme, copy, 0), 0);
    let fd = openat(&mut s, copy, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, fd, buf), b"hello\n");
    assert_eq!(link(&mut s, readme, copy, 0), -errno::EEXIST);
    assert_eq!(link(&mut s, abs, abs_copy, 0), 0);
    assert_eq!(
        ret(
            &mut s,
            nr::READLINKAT,
            [AT_FDCWD, abs_copy, linkbuf, 64, 0, 0]
        ),
        12,
        "a symlink linked as itself"
    );
    assert_eq!(link(&mut s, abs, followed, AT_SYMLINK_FOLLOW), 0);
    let fd = openat(&mut s, followed, O_RDONLY, 0);
    assert_eq!(read_all(&mut s, fd, buf), b"fn main() {}\n");
    assert_eq!(link(&mut s, src, src_copy, 0), -errno::EPERM);
    assert_eq!(link(&mut s, missing, src_copy, 0), -errno::ENOENT);
    assert_eq!(link(&mut s, readme, src_copy, 0x8), -errno::EINVAL);
}

/// A link whose copy a spill cuts short asks for the spill, and the call asked again goes on from
/// where it stopped: the copy holds every byte once.
#[test]
fn a_link_cut_short_by_a_spill_goes_on_when_asked_again() {
    let mut r = Rig::new(2);
    let (big, copy) = (r.path("/big"), r.path("/big.copy"));
    let bytes: Vec<u8> = (0..4 * PAGE).map(|i| (i % 251) as u8).collect();
    let data = r.put(&bytes);
    let buf = r.area(PAGE);
    let mut s = r.sentry();
    // The host's part of a spill: the pages go to the file, and are recorded as spilled.
    let spill = |s: &mut Sentry<'_, SliceMemory<'_>>, first: u32, count: u32| {
        s.with_layer_memory(|mem, image| {
            Layer::reopen(mem, image, 2)
                .unwrap()
                .spilled(first, count)
                .unwrap();
        });
    };
    let fd = openat(&mut s, big, O_CREAT | O_WRONLY, 0o640) as u64;
    for k in 0..4u64 {
        loop {
            match s.syscall(
                nr::WRITE,
                [fd, data + k * PAGE as u64, PAGE as u64, 0, 0, 0],
            ) {
                Step::Spill { first, count } => spill(&mut s, first, count),
                Step::Return(n) => {
                    assert_eq!(n, PAGE as i64);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
    }
    let mut spills = 0;
    loop {
        match s.syscall(nr::LINKAT, [AT_FDCWD, big, AT_FDCWD, copy, 0, 0]) {
            Step::Spill { first, count } => {
                spills += 1;
                spill(&mut s, first, count);
            }
            Step::Return(0) => break,
            other => panic!("{other:?}"),
        }
        assert!(spills < 64, "the link goes on");
    }
    assert!(spills >= 1, "the budget of two pages asked for a spill");
    let fd = openat(&mut s, copy, O_RDONLY, 0);
    let mut got: Vec<u8> = Vec::new();
    loop {
        let n = ret(&mut s, nr::READ, [fd as u64, buf, PAGE as u64, 0, 0, 0]);
        assert!(n >= 0, "read failed with {n}");
        if n == 0 {
            break;
        }
        got.extend(s.memory().bytes(buf, n as usize).unwrap());
    }
    assert!(got == bytes, "every byte copied once");
}
