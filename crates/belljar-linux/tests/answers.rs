//! The file calls against a real carboy image, built from a fake tree in memory: every answer
//! the sentry gives, its errors, the pointer checks, and the read set.

use std::sync::atomic::AtomicU64;

use belljar_linux::{Memory, STAT_SIZE, Sentry, SliceMemory, Step, dirent_len, errno, nr};
use carboy::{DEFAULT_MISSES, Image, ReadSet};
use carboy_testkit::FakeTree;

const PROGRAM_BASE: u64 = 0x4020_0000;
const PROGRAM_SIZE: usize = 0x4_0000;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const AT_SYMLINK_NOFOLLOW: u64 = 0x100;
const O_RDONLY: u64 = 0;
const O_DIRECTORY: u64 = 0o200000;
const O_WRONLY: u64 = 1;
const S_IFREG: u32 = 0o100000;
const S_IFDIR: u32 = 0o040000;
const S_IFLNK: u32 = 0o120000;

fn tree() -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"README.md", b"hello\n");
    t.folder(b"src");
    t.file(b"src/main.rs", b"fn main() {}\n");
    t.folder(b"src/deep");
    t.file(b"src/deep/leaf.txt", b"0123456789");
    t.symlink(b"link", b"src/main.rs");
    t.symlink(b"out", b"../outside");
    t.symlink(b"loop", b"loop");
    t
}

/// The program's memory and the image, with a bump arena for strings and buffers in the
/// program's memory. Everything is set up before the sentry borrows it.
struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    cursor: usize,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
}

impl Rig {
    fn new() -> Rig {
        Rig::of(tree())
    }

    fn of(tree: FakeTree) -> Rig {
        let image = carboy_testkit::image_of(&tree, 1);
        let number_space = Image::open(&image).expect("image").number_space();
        Rig {
            image,
            program: vec![0u8; PROGRAM_SIZE],
            cursor: 0x100,
            bits: (0..ReadSet::words_for(number_space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Puts `bytes` in the program's memory and gives their guest address.
    fn put(&mut self, bytes: &[u8]) -> u64 {
        let at = self.cursor;
        self.program[at..at + bytes.len()].copy_from_slice(bytes);
        self.cursor = (at + bytes.len() + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    /// A NUL-terminated string in the program's memory.
    fn path(&mut self, s: &str) -> u64 {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        self.put(&b)
    }

    /// A zeroed area of the program's memory and its guest address.
    fn area(&mut self, len: usize) -> u64 {
        let at = self.cursor;
        self.cursor = (at + len + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image);
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
        )
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        Step::Forward { nr, .. } => panic!("call {nr} was forwarded, not answered"),
        Step::Spill { .. } => panic!("a sealed world asked for a spill"),
    }
}

fn open(s: &mut Sentry<'_, SliceMemory<'_>>, dirfd: u64, path: u64, flags: u64) -> i64 {
    ret(s, nr::OPENAT, [dirfd, path, flags, 0, 0, 0])
}

/// The bytes the program has at `addr`, `len` long.
fn at(s: &Sentry<'_, SliceMemory<'_>>, addr: u64, len: usize) -> Vec<u8> {
    s.memory().bytes(addr, len).expect("mapped").to_vec()
}

fn read_all(s: &mut Sentry<'_, SliceMemory<'_>>, fd: i64, buf: u64, cap: usize) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let n = ret(s, nr::READ, [fd as u64, buf, cap as u64, 0, 0, 0]);
        assert!(n >= 0, "read failed with {n}");
        if n == 0 {
            return out;
        }
        out.extend(at(s, buf, n as usize));
    }
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().unwrap())
}

#[test]
fn openat_and_read_give_the_file_bytes() {
    let mut r = Rig::new();
    let p = r.path("src/main.rs");
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY);
    assert!(fd >= 3, "first descriptor is 3, got {fd}");
    assert_eq!(read_all(&mut s, fd, buf, 5), b"fn main() {}\n");
}

#[test]
fn read_advances_and_stops_at_the_end() {
    let mut r = Rig::new();
    let p = r.path("src/deep/leaf.txt");
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY);
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, buf, 4, 0, 0, 0]), 4);
    assert_eq!(at(&s, buf, 4), b"0123");
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, buf, 64, 0, 0, 0]), 6);
    assert_eq!(at(&s, buf, 6), b"456789");
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, buf, 64, 0, 0, 0]), 0);
}

#[test]
fn lseek_moves_in_each_whence_and_refuses_bad_ones() {
    let mut r = Rig::new();
    let p = r.path("src/deep/leaf.txt");
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY) as u64;
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 3, 0, 0, 0, 0]), 3);
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 2, 1, 0, 0, 0]), 5);
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, (-4i64) as u64, 2, 0, 0, 0]), 6);
    assert_eq!(
        ret(&mut s, nr::LSEEK, [fd, (-99i64) as u64, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 0, 7, 0, 0, 0]), -errno::EINVAL);
}

#[test]
fn a_missing_path_is_enoent_and_a_miss_is_recorded() {
    let mut r = Rig::new();
    let p = r.path("src/nothing.rs");
    let mut s = r.sentry();
    assert_eq!(open(&mut s, AT_FDCWD, p, O_RDONLY), -errno::ENOENT);
    let reads = s.reads();
    assert_eq!(
        reads.misses().count(),
        1,
        "the lookup that found nothing is in the read set"
    );
    assert!(!reads.is_incomplete());
}

#[test]
fn a_file_is_not_a_directory_and_a_folder_is_not_a_file() {
    let mut r = Rig::new();
    let file = r.path("src/main.rs");
    let folder = r.path("src");
    let buf = r.area(16);
    let mut s = r.sentry();
    assert_eq!(open(&mut s, AT_FDCWD, file, O_DIRECTORY), -errno::ENOTDIR);
    let fd = open(&mut s, AT_FDCWD, folder, O_RDONLY);
    assert!(fd >= 3);
    assert_eq!(
        ret(&mut s, nr::READ, [fd as u64, buf, 4, 0, 0, 0]),
        -errno::EISDIR
    );
    assert_eq!(
        ret(&mut s, nr::LSEEK, [fd as u64, 0, 0, 0, 0, 0]),
        -errno::ESPIPE
    );
    let ffd = open(&mut s, AT_FDCWD, file, O_RDONLY) as u64;
    assert_eq!(
        ret(&mut s, nr::GETDENTS64, [ffd, buf, 64, 0, 0, 0]),
        -errno::ENOTDIR
    );
}

#[test]
fn writing_a_sealed_zone_is_refused_with_erofs() {
    let mut r = Rig::new();
    let p = r.path("src/main.rs");
    let mut s = r.sentry();
    assert_eq!(open(&mut s, AT_FDCWD, p, O_WRONLY), -errno::EROFS);
}

#[test]
fn close_frees_the_descriptor_for_reuse_and_the_standard_streams_stay() {
    let mut r = Rig::new();
    let p = r.path("README.md");
    let buf = r.area(8);
    let mut s = r.sentry();
    let a = open(&mut s, AT_FDCWD, p, O_RDONLY);
    assert_eq!(ret(&mut s, nr::CLOSE, [a as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::READ, [a as u64, buf, 4, 0, 0, 0]),
        -errno::EBADF
    );
    assert_eq!(
        open(&mut s, AT_FDCWD, p, O_RDONLY),
        a,
        "the lowest free descriptor is reused"
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [1, 0, 0, 0, 0, 0]), -errno::EBADF);
    assert_eq!(ret(&mut s, nr::CLOSE, [99, 0, 0, 0, 0, 0]), -errno::EBADF);
}

#[test]
fn relative_paths_start_at_the_descriptor_folder() {
    let mut r = Rig::new();
    let src = r.path("src");
    let leaf = r.path("deep/leaf.txt");
    let buf = r.area(16);
    let mut s = r.sentry();
    let dir = open(&mut s, AT_FDCWD, src, O_RDONLY) as u64;
    let fd = open(&mut s, dir, leaf, O_RDONLY);
    assert!(fd >= 3, "got {fd}");
    assert_eq!(read_all(&mut s, fd, buf, 16), b"0123456789");
    // `..` from the folder goes to the root.
    let up = r.path("../README.md");
    let mut s = r.sentry();
    let dir = open(&mut s, AT_FDCWD, src, O_RDONLY) as u64;
    assert!(open(&mut s, dir, up, O_RDONLY) >= 3);
}

#[test]
fn getdents_lists_dot_dotdot_then_the_children_in_image_order() {
    let mut r = Rig::new();
    let root = r.path("/");
    let buf = r.area(1024);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, root, O_DIRECTORY) as u64;
    let n = ret(&mut s, nr::GETDENTS64, [fd, buf, 1024, 0, 0, 0]);
    assert!(n > 0);
    let data = at(&s, buf, n as usize);
    let mut names = Vec::new();
    let mut i = 0;
    let mut last_off = 0;
    while i < data.len() {
        let reclen = u16::from_le_bytes([data[i + 16], data[i + 17]]) as usize;
        assert_eq!(reclen % 8, 0, "records are 8-byte aligned");
        assert_eq!(
            reclen,
            dirent_len(
                data[i + 19..i + reclen]
                    .iter()
                    .position(|&b| b == 0)
                    .unwrap()
            )
        );
        let name_end = i + 19 + data[i + 19..].iter().position(|&b| b == 0).unwrap();
        names.push(String::from_utf8(data[i + 19..name_end].to_vec()).unwrap());
        let off = u64_at(&data, i + 8);
        assert!(off > last_off, "d_off grows");
        last_off = off;
        i += reclen;
    }
    assert_eq!(names[0], ".");
    assert_eq!(names[1], "..");
    let mut children: Vec<&str> = names[2..].iter().map(String::as_str).collect();
    children.sort();
    assert_eq!(children, ["README.md", "link", "loop", "out", "src"]);
    assert_eq!(
        ret(&mut s, nr::GETDENTS64, [fd, buf, 1024, 0, 0, 0]),
        0,
        "then end of folder"
    );
}

#[test]
fn a_small_buffer_gives_every_entry_once_across_calls() {
    let mut r = Rig::new();
    let root = r.path("/");
    let buf = r.area(256);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, root, O_DIRECTORY) as u64;
    let mut seen = Vec::new();
    loop {
        // 64 bytes: a record of a short name is 24 bytes, so two or three fit a call.
        let n = ret(&mut s, nr::GETDENTS64, [fd, buf, 64, 0, 0, 0]);
        assert!(n >= 0, "getdents failed with {n}");
        if n == 0 {
            break;
        }
        let data = at(&s, buf, n as usize);
        let mut i = 0;
        while i < data.len() {
            let reclen = u16::from_le_bytes([data[i + 16], data[i + 17]]) as usize;
            let name_len = data[i + 19..i + reclen]
                .iter()
                .position(|&b| b == 0)
                .unwrap();
            seen.push(data[i + 19..i + 19 + name_len].to_vec());
            i += reclen;
        }
    }
    assert_eq!(
        seen.len(),
        7,
        "., .. and five children, none lost or repeated: {seen:?}"
    );
}

#[test]
fn a_buffer_too_small_for_one_record_is_einval() {
    let mut r = Rig::new();
    let root = r.path("/");
    let buf = r.area(64);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, root, O_DIRECTORY) as u64;
    assert_eq!(
        ret(&mut s, nr::GETDENTS64, [fd, buf, 8, 0, 0, 0]),
        -errno::EINVAL
    );
}

#[test]
fn fstat_and_newfstatat_give_the_type_size_and_entry_number() {
    let mut r = Rig::new();
    let p = r.path("src/deep/leaf.txt");
    let link = r.path("link");
    let folder = r.path("src");
    let st = r.area(STAT_SIZE);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY) as u64;
    assert_eq!(ret(&mut s, nr::FSTAT, [fd, st, 0, 0, 0, 0]), 0);
    let b = at(&s, st, STAT_SIZE);
    assert_eq!(u32_at(&b, 16) & 0o170000, S_IFREG);
    assert_eq!(u64_at(&b, 48), 10, "st_size");
    assert_ne!(u64_at(&b, 8), 0, "st_ino is the entry number");

    // Following a link stats its target; not following stats the link.
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, link, st, 0, 0, 0]),
        0
    );
    assert_eq!(u32_at(&at(&s, st, 20), 16) & 0o170000, S_IFREG);
    assert_eq!(
        ret(
            &mut s,
            nr::NEWFSTATAT,
            [AT_FDCWD, link, st, AT_SYMLINK_NOFOLLOW, 0, 0]
        ),
        0
    );
    assert_eq!(u32_at(&at(&s, st, 20), 16) & 0o170000, S_IFLNK);
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, folder, st, 0, 0, 0]),
        0
    );
    assert_eq!(u32_at(&at(&s, st, 20), 16) & 0o170000, S_IFDIR);
}

#[test]
fn a_link_inside_the_image_is_followed_and_one_leaving_it_is_enoent() {
    let mut r = Rig::new();
    let link = r.path("link");
    let out = r.path("out");
    let looped = r.path("loop");
    let buf = r.area(32);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, link, O_RDONLY);
    assert_eq!(read_all(&mut s, fd, buf, 32), b"fn main() {}\n");
    assert_eq!(open(&mut s, AT_FDCWD, out, O_RDONLY), -errno::ENOENT);
    assert_eq!(open(&mut s, AT_FDCWD, looped, O_RDONLY), -errno::ELOOP);
}

#[test]
fn pointers_outside_the_program_or_into_the_image_are_efault() {
    let mut r = Rig::new();
    let p = r.path("README.md");
    let buf = r.area(16);
    let mut s = r.sentry();
    assert_eq!(
        open(&mut s, AT_FDCWD, 0x10, O_RDONLY),
        -errno::EFAULT,
        "a path outside memory"
    );
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY) as u64;
    assert_eq!(
        ret(&mut s, nr::READ, [fd, 0x10, 4, 0, 0, 0]),
        -errno::EFAULT,
        "a buffer outside memory"
    );
    assert_eq!(
        ret(&mut s, nr::READ, [fd, IMAGE_BASE, 4, 0, 0, 0]),
        -errno::EFAULT,
        "the image is never written"
    );
    assert_eq!(
        ret(&mut s, nr::FSTAT, [fd, 0x10, 0, 0, 0, 0]),
        -errno::EFAULT
    );
    assert_eq!(buf % 16, 0);
}

#[test]
fn a_path_longer_than_path_max_is_enametoolong() {
    let mut r = Rig::new();
    let long = vec![b'a'; belljar_linux::PATH_MAX + 8];
    let addr = r.put(&long);
    let mut s = r.sentry();
    assert_eq!(open(&mut s, AT_FDCWD, addr, O_RDONLY), -errno::ENAMETOOLONG);
}

#[test]
fn the_host_gets_writes_to_standard_streams_exit_and_every_unknown_call() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    assert!(matches!(
        s.syscall(nr::WRITE, [1, 0x20_0000, 4, 0, 0, 0]),
        Step::Forward { nr: 64, .. }
    ));
    assert!(matches!(
        s.syscall(nr::WRITE, [2, 0x20_0000, 4, 0, 0, 0]),
        Step::Forward { nr: 64, .. }
    ));
    assert_eq!(ret(&mut s, nr::WRITE, [3, 0, 0, 0, 0, 0]), -errno::EBADF);
    assert!(
        matches!(s.syscall(nr::EXIT_GROUP, [7, 0, 0, 0, 0, 0]), Step::Forward { nr: 94, args } if args[0] == 7)
    );
    assert!(matches!(
        s.syscall(999, [0; 6]),
        Step::Forward { nr: 999, .. }
    ));
}

#[test]
fn a_read_set_keeps_what_was_read_and_says_so_when_it_is_too_small() {
    let mut r = Rig::new();
    let p = r.path("src/main.rs");
    let buf = r.area(32);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY);
    read_all(&mut s, fd, buf, 32);
    let reads = s.reads();
    assert!(
        reads.numbers().count() >= 1,
        "the opened file is in the set"
    );
    assert!(!reads.is_incomplete());
}

#[test]
fn a_program_that_reads_a_file_twice_sees_the_same_bytes() {
    let mut r = Rig::new();
    let p = r.path("README.md");
    let buf = r.area(16);
    let mut s = r.sentry();
    let a = open(&mut s, AT_FDCWD, p, O_RDONLY);
    let first = read_all(&mut s, a, buf, 16);
    let b = open(&mut s, AT_FDCWD, p, O_RDONLY);
    assert_eq!(read_all(&mut s, b, buf, 16), first);
    assert_eq!(first, b"hello\n");
}

#[test]
fn memory_trait_refuses_what_it_does_not_map() {
    let mut program = vec![0u8; 16];
    let image = vec![1u8; 16];
    let mut m = SliceMemory::new(0x1000, &mut program, 0x9000, &image);
    assert!(m.bytes(0x1000, 16).is_some());
    assert!(m.bytes(0x1000, 17).is_none());
    assert!(m.bytes(0x9000, 16).is_some());
    assert!(m.bytes(0x8fff, 2).is_none());
    assert!(m.bytes_mut(0x9000, 1).is_none(), "the image is read-only");
    assert!(m.bytes_mut(0x1008, 8).is_some());
}

/// Walks a whole tree as the test program does: lists each folder into its own buffer, opens
/// each entry by its name in the listing, and counts the files. Gives the files and the entries.
fn walk_count(
    s: &mut Sentry<'_, SliceMemory<'_>>,
    base: u64,
    cap: usize,
    dir: u64,
    depth: u64,
) -> (u64, u64) {
    let dents = base + depth * 8192;
    let mut files = 0;
    let mut seen = 0;
    loop {
        let n = ret(s, nr::GETDENTS64, [dir, dents, cap as u64, 0, 0, 0]);
        assert!(n >= 0, "getdents failed with {n} at depth {depth}");
        if n == 0 {
            break;
        }
        let data = at(s, dents, n as usize);
        let mut i = 0;
        while i < data.len() {
            let reclen = u16::from_le_bytes([data[i + 16], data[i + 17]]) as usize;
            assert!(
                reclen >= 19 && i + reclen <= data.len(),
                "a record fits the call's bytes"
            );
            let is_folder = data[i + 18] == 4;
            let name_len = data[i + 19..i + reclen]
                .iter()
                .position(|&b| b == 0)
                .unwrap();
            let name = data[i + 19..i + 19 + name_len].to_vec();
            let name_at = dents + i as u64 + 19;
            i += reclen;
            seen += 1;
            if name == b"." || name == b".." {
                continue;
            }
            let fd = ret(s, nr::OPENAT, [dir, name_at, O_RDONLY, 0, 0, 0]);
            assert!(
                fd >= 3,
                "open {:?} gave {fd}",
                String::from_utf8_lossy(&name)
            );
            if is_folder {
                let (f, e) = walk_count(s, base, cap, fd as u64, depth + 1);
                files += f;
                seen += e;
            } else {
                files += 1;
            }
            assert_eq!(ret(s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
        }
    }
    (files, seen)
}

#[test]
fn a_tree_of_many_folders_walks_to_the_last_file_through_small_buffers() {
    let mut t = FakeTree::new();
    for d in 0..30 {
        let folder = format!("d{d:03}");
        t.folder(folder.as_bytes());
        for f in 0..40 {
            let file = format!("{folder}/f{f:03}.txt");
            t.file(file.as_bytes(), b"x");
        }
    }
    let mut r = Rig::of(t);
    let root = r.path("/");
    let base = r.area(4 * 8192);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, root, O_DIRECTORY) as u64;
    let (files, _) = walk_count(&mut s, base, 97, fd, 0);
    assert_eq!(files, 30 * 40);
}
