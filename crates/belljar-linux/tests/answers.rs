//! The calls against a real carboy image, built from a fake tree in memory: every answer the
//! sentry gives, its errors, the pointer checks, and the read set; and the calls about the process,
//! its streams and its devices that a dynamically linked program makes.

use std::sync::atomic::AtomicU64;

use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::{Memory, STAT_SIZE, Sentry, SliceMemory, Step, dirent_len, errno, nr};
use belljar_testkit::image::FakeTree;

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
    table: Box<belljar_linux::Processes>,
}

impl Rig {
    fn new() -> Rig {
        Rig::of(tree())
    }

    fn of(tree: FakeTree) -> Rig {
        let image = belljar_testkit::image::image_of(&tree, 1);
        let number_space = Image::open(&image).expect("image").number_space();
        Rig {
            image,
            program: vec![0u8; PROGRAM_SIZE],
            cursor: 0x100,
            bits: (0..ReadSet::words_for(number_space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
            table: Box::new(belljar_linux::Processes::NEW),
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
            &mut self.table,
        )
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, nr: u64, args: [u64; 6]) -> i64 {
    match s.syscall(nr, args) {
        Step::Return(v) => v,
        Step::Forward { nr, .. } => panic!("call {nr} was forwarded, not answered"),
        Step::Spill { .. } => panic!("a sealed world asked for a spill"),
        other => panic!("the call asked the host for {other:?}"),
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
fn preadv2_reads_at_an_offset_or_at_the_position_and_refuses_an_unknown_flag() {
    let mut r = Rig::new();
    let p = r.path("src/deep/leaf.txt");
    let buf = r.area(64);
    // One empty buffer, then one of 4 bytes: the first that is not empty takes the read.
    let mut table = Vec::new();
    for (base, len) in [(buf, 0u64), (buf + 16, 4)] {
        table.extend(base.to_le_bytes());
        table.extend(len.to_le_bytes());
    }
    let iov = r.put(&table);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, p, O_RDONLY) as u64;
    // At an offset: the bytes from there, and the position stays where it was.
    assert_eq!(ret(&mut s, nr::PREADV2, [fd, iov, 2, 3, 0, 0]), 4);
    assert_eq!(at(&s, buf + 16, 4), b"3456");
    // At -1: from the file's position, which moves.
    let at_position = u64::MAX;
    assert_eq!(ret(&mut s, nr::PREADV2, [fd, iov, 2, at_position, 0, 0]), 4);
    assert_eq!(at(&s, buf + 16, 4), b"0123");
    assert_eq!(ret(&mut s, nr::PREADV2, [fd, iov, 2, at_position, 0, 0]), 4);
    assert_eq!(at(&s, buf + 16, 4), b"4567");
    // A hint flag changes nothing; an unknown flag is refused.
    assert_eq!(ret(&mut s, nr::PREADV2, [fd, iov, 2, 0, 0, 8]), 4);
    assert_eq!(
        ret(&mut s, nr::PREADV2, [fd, iov, 2, 0, 0, 0x20]),
        -errno::ENOTSUP
    );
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
    // A standard stream is the host's: closing it is answered 0, as Linux does.
    assert_eq!(ret(&mut s, nr::CLOSE, [1, 0, 0, 0, 0, 0]), 0);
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
fn a_sealed_world_has_a_working_folder_in_the_image_and_a_umask() {
    let mut r = Rig::new();
    let src = r.path("src");
    let deep = r.path("deep");
    let leaf = r.path("deep/leaf.txt");
    let main = r.path("main.rs");
    let readme = r.path("README.md");
    let up = r.path("../..");
    let missing = r.path("/nothing");
    let file = r.path("/README.md");
    let buf = r.area(32);
    let mut s = r.sentry();
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 32, 0, 0, 0, 0]), 2);
    assert_eq!(ret(&mut s, nr::CHDIR, [src, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 32, 0, 0, 0, 0]), 5);
    assert_eq!(at(&s, buf, 5), b"/src\0");
    // Relative paths start in it, and `..` goes up.
    assert!(open(&mut s, AT_FDCWD, main, O_RDONLY) >= 3);
    assert_eq!(open(&mut s, AT_FDCWD, readme, O_RDONLY), -(errno::ENOENT));
    assert_eq!(ret(&mut s, nr::CHDIR, [deep, 0, 0, 0, 0, 0]), 0);
    assert_eq!(at(&s, buf, 5), b"/src\0");
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 32, 0, 0, 0, 0]), 10);
    assert_eq!(at(&s, buf, 10), b"/src/deep\0");
    assert!(open(&mut s, AT_FDCWD, leaf, O_RDONLY) == -(errno::ENOENT));
    assert_eq!(ret(&mut s, nr::CHDIR, [up, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::GETCWD, [buf, 32, 0, 0, 0, 0]), 2);
    // A file and a missing name are refused.
    assert_eq!(
        ret(&mut s, nr::CHDIR, [missing, 0, 0, 0, 0, 0]),
        -(errno::ENOENT)
    );
    assert_eq!(ret(&mut s, nr::CHDIR, [file, 0, 0, 0, 0, 0]), -20);
    assert_eq!(ret(&mut s, nr::UMASK, [0o077, 0, 0, 0, 0, 0]), 0o022);
    assert_eq!(ret(&mut s, nr::UMASK, [0o022, 0, 0, 0, 0, 0]), 0o077);
}

#[test]
fn a_sealed_world_refuses_links_and_owners_and_answers_getrusage() {
    let mut r = Rig::new();
    let file = r.path("/README.md");
    let me = r.path("/proc/self/exe");
    let buf = r.area(160);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, file, O_RDONLY) as u64;
    let erofs = -(errno::EROFS);
    assert_eq!(
        ret(&mut s, nr::LINKAT, [AT_FDCWD, file, AT_FDCWD, file, 0, 0]),
        erofs
    );
    assert_eq!(ret(&mut s, nr::FCHOWN, [fd, 0, 0, 0, 0, 0]), erofs);
    assert_eq!(
        ret(&mut s, nr::FCHOWN, [99, 0, 0, 0, 0, 0]),
        -(errno::EBADF)
    );
    assert_eq!(
        ret(&mut s, nr::FCHOWNAT, [AT_FDCWD, file, 0, 0, 0, 0]),
        erofs
    );
    assert_eq!(ret(&mut s, nr::GETRUSAGE, [0, buf, 0, 0, 0, 0]), 0);
    assert_eq!(at(&s, buf, 144), vec![0; 144]);
    // The program the host loaded has no path of its own.
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, me, buf, 64, 0, 0]),
        -(errno::ENOENT)
    );
}

#[test]
fn listed_files_still_resolve_by_folder_and_name_and_follow_links() {
    let mut tree = FakeTree::new();
    tree.folder(b"dir");
    tree.file(b"dir/a", b"first");
    tree.file(b"dir/b", b"second");
    tree.file(b"a", b"root");
    tree.symlink(b"dir/c", b"../a");
    let mut r = Rig::of(tree);
    let dir = r.path("dir");
    let a = r.path("a");
    let b = r.path("b");
    let c = r.path("c");
    let buf = r.area(512);
    let mut s = r.sentry();
    let fd = open(&mut s, AT_FDCWD, dir, O_DIRECTORY) as u64;
    assert!(ret(&mut s, nr::GETDENTS64, [fd, buf, 512, 0, 0, 0]) > 0);
    assert_eq!(open(&mut s, 9999, a, O_RDONLY), -errno::EBADF);
    for (base, name, expected) in [
        (AT_FDCWD, a, &b"root"[..]),
        (fd, a, b"first"),
        (fd, b, b"second"),
        (fd, c, b"root"),
        (fd, a, b"first"),
    ] {
        let file = open(&mut s, base, name, O_RDONLY);
        assert_eq!(read_all(&mut s, file, buf, 3), expected);
        let args = [file as u64, 0, 0, 0, 0, 0];
        assert_eq!(ret(&mut s, nr::CLOSE, args), 0);
        assert_eq!(ret(&mut s, nr::CLOSE, args), -errno::EBADF);
    }
    assert!(!s.reads().is_incomplete());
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
    let buf = r.area(4);
    let mut s = r.sentry();
    assert!(matches!(
        s.syscall(nr::WRITE, [1, buf, 4, 0, 0, 0]),
        Step::Forward { nr: 64, .. }
    ));
    assert!(matches!(
        s.syscall(nr::WRITE, [2, buf, 4, 0, 0, 0]),
        Step::Forward { nr: 64, .. }
    ));
    // The host reads only a buffer the memory holds.
    assert_eq!(
        ret(&mut s, nr::WRITE, [1, 0x20_0000, 4, 0, 0, 0]),
        -errno::EFAULT
    );
    assert_eq!(
        ret(&mut s, nr::GETRANDOM, [0x20_0000, 4, 0, 0, 0, 0]),
        -errno::EFAULT
    );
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

// The calls a dynamically linked program makes at start-up.

const S_IFIFO: u32 = 0o010000;
const S_IFCHR: u32 = 0o020000;

#[test]
fn faccessat_says_whether_a_path_exists_and_refuses_a_write_to_a_sealed_world() {
    let mut rig = Rig::new();
    let (readme, missing, src) = (rig.path("/README.md"), rig.path("/nope"), rig.path("src"));
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, readme, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, readme, 4, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, readme, 2, 0, 0, 0]),
        -errno::EROFS
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, readme, 1, 0, 0, 0]),
        -errno::EACCES,
        "0644 is not runnable"
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, src, 1, 0, 0, 0]),
        0,
        "a folder is searched"
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, missing, 0, 0, 0, 0]),
        -errno::ENOENT
    );
    assert_eq!(
        ret(&mut s, nr::FACCESSAT2, [AT_FDCWD, readme, 8, 0, 0, 0]),
        -errno::EINVAL
    );
}

#[test]
fn only_the_landlock_version_query_is_answered() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let nr = nr::LANDLOCK_CREATE_RULESET;
    assert_eq!(nr, 444);
    assert_eq!(ret(&mut s, nr, [0, 0, 1, 7, 8, 9]), -errno::ENOSYS);
    for args in [[0x1000, 8, 0, 0, 0, 0], [0, 0, 2, 0, 0, 0]] {
        assert_eq!(s.syscall(nr, args), Step::Forward { nr, args });
    }
}

#[test]
fn the_process_is_one_process_of_uid_0_with_fixed_limits_and_name() {
    let mut rig = Rig::new();
    let (limit, uts, name) = (rig.area(16), rig.area(6 * 65), rig.area(16));
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::GETTID, [0; 6]), 1);
    assert_eq!(ret(&mut s, nr::SET_TID_ADDRESS, [0x1000, 0, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::GETUID, [0; 6]), 0);
    assert_eq!(ret(&mut s, nr::GETEGID, [0; 6]), 0);
    assert_eq!(
        ret(&mut s, nr::GETGROUPS, [0; 6]),
        0,
        "no supplementary group"
    );
    assert_eq!(ret(&mut s, nr::GETGROUPS, [16, 0x1000, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::GETGROUPS, [u32::MAX as u64, 0x1000, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::SET_ROBUST_LIST, [0x1000, 24, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::RSEQ, [0x1000, 32, 0, 0, 0, 0]),
        -errno::ENOSYS
    );
    // A file system with no `fallocate`, for a descriptor that is open; a closed one is EBADF.
    assert_eq!(
        ret(&mut s, nr::FALLOCATE, [1, 0, 0, 4096, 0, 0]),
        -errno::ENOTSUP
    );
    assert_eq!(
        ret(&mut s, nr::FALLOCATE, [99, 0, 0, 4096, 0, 0]),
        -errno::EBADF
    );
    // Go checks for process descriptors and goes on without them.
    assert_eq!(
        ret(&mut s, nr::PIDFD_OPEN, [1, 0, 0, 0, 0, 0]),
        -errno::ENOSYS
    );
    assert_eq!(
        ret(&mut s, nr::PIDFD_SEND_SIGNAL, [3, 0, 0, 0, 0, 0]),
        -errno::ENOSYS
    );
    assert_eq!(ret(&mut s, nr::PRLIMIT64, [0, 3, 0, limit, 0, 0]), 0);
    assert_eq!(u64_at(&at(&s, limit, 16), 0), 8 << 20, "an 8 MiB stack");
    assert_eq!(
        ret(&mut s, nr::PRLIMIT64, [0, 3, limit, 0, 0, 0]),
        -1,
        "a change is EPERM"
    );
    assert_eq!(
        ret(&mut s, nr::PRLIMIT64, [0, 99, 0, limit, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(ret(&mut s, nr::UNAME, [uts, 0, 0, 0, 0, 0]), 0);
    let u = at(&s, uts, 6 * 65);
    assert_eq!(&u[..6], b"Linux\0");
    assert_eq!(&u[4 * 65..4 * 65 + 8], b"aarch64\0");
    assert_eq!(
        ret(&mut s, nr::PRCTL, [15, name, 0, 0, 0, 0]),
        0,
        "PR_SET_NAME"
    );
    assert_eq!(
        ret(&mut s, nr::PRCTL, [16, name, 0, 0, 0, 0]),
        0,
        "PR_GET_NAME"
    );
    assert_eq!(&at(&s, name, 8), b"program\0");
    assert_eq!(ret(&mut s, nr::PRCTL, [999, 0, 0, 0, 0, 0]), -errno::EINVAL);
    assert_eq!(
        ret(&mut s, nr::SOCKET, [1, 1, 0, 0, 0, 0]),
        -errno::EACCES,
        "no socket"
    );
    assert_eq!(
        ret(&mut s, nr::IOCTL, [1, 0x5401, 0, 0, 0, 0]),
        -25,
        "output is not a terminal"
    );
}

#[test]
fn a_signal_handler_is_accepted_and_the_old_one_reads_as_the_default() {
    let mut rig = Rig::new();
    let old = rig.put(&[0xAB; 32]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::RT_SIGACTION, [11, 0, old, 8, 0, 0]), 0);
    assert_eq!(at(&s, old, 32), vec![0; 32]);
    assert_eq!(ret(&mut s, nr::RT_SIGPROCMASK, [0, 0, old, 8, 0, 0]), 0);
}

/// A regression: the old mask of `rt_sigprocmask` is 8 bytes, and the bytes after it are the
/// program's. The sentry chose the call by its arguments, wrote `struct sigaction`'s 32 bytes there,
/// and coreutils `sort` stopped on its stack guard.
#[test]
fn each_signal_call_writes_only_its_own_old_value() {
    let mut rig = Rig::new();
    let mask = rig.put(&[0xAB; 32]);
    let stack = rig.put(&[0xAB; 32]);
    let mut s = rig.sentry();
    // rt_sigprocmask(SIG_BLOCK, set, oset, 8): only the 8 bytes of the old mask.
    assert_eq!(
        ret(&mut s, nr::RT_SIGPROCMASK, [0, stack, mask, 8, 0, 0]),
        0
    );
    assert_eq!(at(&s, mask, 8), vec![0; 8], "the old mask is empty");
    assert_eq!(
        at(&s, mask + 8, 24),
        vec![0xAB; 24],
        "the bytes after it are untouched"
    );
    // sigaltstack(ss, old_ss) has two arguments; whatever the others hold, the old stack is
    // written, 24 bytes with SS_DISABLE.
    assert_eq!(ret(&mut s, nr::SIGALTSTACK, [0, stack, 7, 8, 0, 0]), 0);
    let old = at(&s, stack, 32);
    assert_eq!(old[8], 2, "SS_DISABLE");
    assert_eq!(&old[24..], &[0xAB; 8], "only 24 bytes");
    // A size of sigset other than 8 is EINVAL, as Linux answers.
    assert_eq!(
        ret(&mut s, nr::RT_SIGPROCMASK, [0, 0, mask, 16, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::RT_SIGACTION, [11, 0, mask, 16, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::RT_SIGPROCMASK, [3, stack, mask, 8, 0, 0]),
        -errno::EINVAL,
        "no such how"
    );
}

/// bash asks for its real, effective and saved IDs at start: root, three times.
#[test]
fn getresuid_and_getresgid_say_root() {
    let mut rig = Rig::new();
    let ids = rig.put(&[0xAB; 16]);
    let mut s = rig.sentry();
    for call in [nr::GETRESUID, nr::GETRESGID] {
        assert_eq!(ret(&mut s, call, [ids, ids + 4, ids + 8, 0, 0, 0]), 0);
        assert_eq!(at(&s, ids, 16), [&[0u8; 12][..], &[0xAB; 4]].concat());
        assert_eq!(
            ret(&mut s, call, [ids, 8, ids + 8, 0, 0, 0]),
            -errno::EFAULT
        );
    }
}

/// The world's process leads its group and its session, as a shell asks at start.
#[test]
fn the_process_leads_its_group_and_session() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for call in [nr::GETPGID, nr::GETSID] {
        assert_eq!(ret(&mut s, call, [0, 0, 0, 0, 0, 0]), 1);
        assert_eq!(ret(&mut s, call, [1, 0, 0, 0, 0, 0]), 1);
        assert_eq!(ret(&mut s, call, [7, 0, 0, 0, 0, 0]), -errno::ESRCH);
    }
    // A session leader stays in its group, as on Linux.
    assert_eq!(ret(&mut s, nr::SETPGID, [0, 0, 0, 0, 0, 0]), -1, "EPERM");
    assert_eq!(ret(&mut s, nr::SETPGID, [0, 5, 0, 0, 0, 0]), -1, "EPERM");
    assert_eq!(ret(&mut s, nr::SETSID, [0; 6]), -1, "EPERM");
    assert_eq!(ret(&mut s, nr::SETPGID, [5, 0, 0, 0, 0, 0]), -errno::ESRCH);
    // No descriptor is a socket.
    assert_eq!(
        ret(&mut s, nr::GETPEERNAME, [0, 0, 0, 0, 0, 0]),
        -88,
        "ENOTSOCK"
    );
    assert_eq!(
        ret(&mut s, nr::GETSOCKNAME, [40, 0, 0, 0, 0, 0]),
        -errno::EBADF
    );
}

/// `sysinfo` reports the world's time, its memory and its threads; coreutils `sort` sizes its
/// buffer from it.
#[test]
fn clock_reads_match_wide_conversion_across_the_fast_path_boundary() {
    let limit = u64::MAX / 125;
    for frequency in [0, 24_000_000, 25_000_000] {
        let mut rig = Rig::new();
        let ts = rig.area(16);
        let mut s = rig.sentry().with_clock(belljar_linux::Clock {
            epoch_ns: -1,
            start: 1,
            frequency,
        });
        for now in [0, 1, 2, 3, 4, limit, limit + 1, limit + 2, u64::MAX] {
            s.at(now);
            let ns =
                u128::from(now.saturating_sub(1)) * 1_000_000_000 / u128::from(frequency.max(1));
            let expected = ns.min(i64::MAX as u128) as i64 - 1;
            assert_eq!(ret(&mut s, nr::CLOCK_GETTIME, [0, ts, 0, 0, 0, 0]), 0);
            let out = at(&s, ts, 16);
            assert_eq!(u64_at(&out, 0) as i64, expected.div_euclid(1_000_000_000));
            assert_eq!(u64_at(&out, 8) as i64, expected.rem_euclid(1_000_000_000));
        }
    }
}

#[test]
fn sysinfo_reports_the_worlds_memory_time_and_threads() {
    let mut rig = Rig::new();
    let info = rig.put(&[0xAB; 120]);
    let mut s = rig.sentry().with_clock(belljar_linux::Clock {
        epoch_ns: 0,
        start: 0,
        frequency: 24_000_000,
    });
    s.at(24_000_000 * 3);
    assert_eq!(ret(&mut s, nr::SYSINFO, [info, 0, 0, 0, 0, 0]), 0);
    let out = at(&s, info, 120);
    assert_eq!(u64_at(&out, 0), 3, "seconds since the world's start");
    let total = u64_at(&out, 32);
    assert!(total > 0, "the memory the world may use");
    assert!(u64_at(&out, 40) <= total, "free is part of it");
    assert_eq!(u64_at(&out, 64), 0, "no swap");
    assert_eq!(u16::from_le_bytes([out[80], out[81]]), 1, "one thread");
    assert_eq!(
        u32::from_le_bytes(out[104..108].try_into().unwrap()),
        1,
        "in bytes"
    );
    assert_eq!(&out[112..], &[0xAB; 8], "112 bytes, no more");
    assert_eq!(ret(&mut s, nr::SYSINFO, [8, 0, 0, 0, 0, 0]), -errno::EFAULT);
}

#[test]
fn the_clocks_count_from_the_worlds_start() {
    let mut rig = Rig::new();
    let (ts, tv) = (rig.area(16), rig.area(16));
    let epoch = 1_700_000_000_000_000_000i64;
    let mut s = rig.sentry().with_clock(belljar_linux::Clock {
        epoch_ns: epoch,
        start: 100,
        frequency: 24_000_000,
    });
    // One and a half seconds after the start.
    s.at(100 + 36_000_000);
    assert_eq!(ret(&mut s, nr::CLOCK_GETTIME, [0, ts, 0, 0, 0, 0]), 0);
    let t = at(&s, ts, 16);
    assert_eq!(u64_at(&t, 0), 1_700_000_001, "real time, seconds");
    assert_eq!(u64_at(&t, 8), 500_000_000, "and nanoseconds");
    assert_eq!(ret(&mut s, nr::CLOCK_GETTIME, [1, ts, 0, 0, 0, 0]), 0);
    let t = at(&s, ts, 16);
    assert_eq!(
        (u64_at(&t, 0), u64_at(&t, 8)),
        (1, 500_000_000),
        "monotonic, from the start"
    );
    assert_eq!(ret(&mut s, nr::GETTIMEOFDAY, [tv, 0, 0, 0, 0, 0]), 0);
    assert_eq!(u64_at(&at(&s, tv, 16), 8), 500_000, "microseconds");
    assert_eq!(ret(&mut s, nr::CLOCK_GETRES, [1, ts, 0, 0, 0, 0]), 0);
    assert_eq!(u64_at(&at(&s, ts, 16), 8), 42, "a 24 MHz tick, rounded up");
    assert_eq!(
        ret(&mut s, nr::CLOCK_GETTIME, [99, ts, 0, 0, 0, 0]),
        -errno::EINVAL
    );
}

#[test]
fn the_standard_streams_are_pipes_and_the_working_folder_is_the_root() {
    let mut rig = Rig::new();
    let (st, buf, cwd) = (rig.area(STAT_SIZE), rig.area(16), rig.area(16));
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::FSTAT, [1, st, 0, 0, 0, 0]), 0);
    assert_eq!(u32_at(&at(&s, st, STAT_SIZE), 16) & 0o170000, S_IFIFO);
    assert_eq!(
        s.syscall(nr::READ, [0, buf, 16, 0, 0, 0]),
        Step::Forward {
            nr: nr::READ,
            args: [0, buf, 16, 0, 0, 0]
        },
        "the host gives the input"
    );
    assert_eq!(
        s.syscall(nr::READ, [0, buf, 1 << 30, 0, 0, 0]),
        Step::Forward {
            nr: nr::READ,
            args: [0, buf, belljar_linux::INPUT_READ, 0, 0, 0]
        },
        "a read of the input asks for a bounded answer"
    );
    assert_eq!(
        ret(&mut s, nr::CLOSE, [1, 0, 0, 0, 0, 0]),
        0,
        "closing the output is fine"
    );
    assert_eq!(ret(&mut s, nr::GETCWD, [cwd, 16, 0, 0, 0, 0]), 2);
    assert_eq!(at(&s, cwd, 2), b"/\0");
    assert_eq!(
        ret(&mut s, nr::GETCWD, [cwd, 1, 0, 0, 0, 0]),
        -errno::ERANGE
    );
}

#[test]
fn the_devices_answer_as_linux_does_and_random_bytes_come_from_the_host() {
    let mut rig = Rig::new();
    let (null, zero, full, random) = (
        rig.path("/dev/null"),
        rig.path("/dev/zero"),
        rig.path("/dev/full"),
        rig.path("/dev/urandom"),
    );
    let (buf, st) = (rig.put(&[0xAB; 8]), rig.area(STAT_SIZE));
    let mut s = rig.sentry();
    let n = open(&mut s, AT_FDCWD, null, 2);
    assert!(n >= 3);
    assert_eq!(ret(&mut s, nr::READ, [n as u64, buf, 8, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [n as u64, buf, 8, 0, 0, 0]), 8);
    assert_eq!(ret(&mut s, nr::FSTAT, [n as u64, st, 0, 0, 0, 0]), 0);
    let stat = at(&s, st, STAT_SIZE);
    assert_eq!(u32_at(&stat, 16) & 0o170000, S_IFCHR);
    assert_eq!(u64_at(&stat, 32), (1 << 8) | 3, "major 1, minor 3");
    assert_eq!(ret(&mut s, nr::CLOSE, [n as u64, 0, 0, 0, 0, 0]), 0);
    let z = open(&mut s, AT_FDCWD, zero, 0) as u64;
    assert_eq!(ret(&mut s, nr::READ, [z, buf, 8, 0, 0, 0]), 8);
    assert_eq!(at(&s, buf, 8), vec![0; 8]);
    let f = open(&mut s, AT_FDCWD, full, 1) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [f, buf, 8, 0, 0, 0]), -errno::ENOSPC);
    let r = open(&mut s, AT_FDCWD, random, 0) as u64;
    assert!(matches!(
        s.syscall(nr::READ, [r, buf, 8, 0, 0, 0]),
        Step::Forward { nr: nr::GETRANDOM, args: [b, 8, 0, 0, 0, 0] } if b == buf
    ));
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, null, st, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::FACCESSAT, [AT_FDCWD, null, 6, 0, 0, 0]), 0);
    assert_eq!(open(&mut s, AT_FDCWD, null, O_DIRECTORY), -errno::ENOTDIR);
}

#[test]
fn fcntl_reports_flags_duplicates_image_files_and_grants_every_lock() {
    let mut rig = Rig::new();
    let (readme, buf, lock) = (rig.path("/README.md"), rig.area(16), rig.put(&[0u8; 32]));
    let mut s = rig.sentry();
    let fd = open(&mut s, AT_FDCWD, readme, O_RDONLY) as u64;
    assert_eq!(
        ret(&mut s, nr::FCNTL, [fd, 3, 0, 0, 0, 0]),
        0,
        "F_GETFL: read-only"
    );
    assert_eq!(
        ret(&mut s, nr::FCNTL, [1, 3, 0, 0, 0, 0]),
        1,
        "the output is write-only"
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, 2, 1, 0, 0, 0]), 0, "F_SETFD");
    let dup = ret(&mut s, nr::FCNTL, [fd, 1030, 10, 0, 0, 0]);
    assert!(dup >= 10, "F_DUPFD_CLOEXEC from 10");
    assert_eq!(read_all(&mut s, dup, buf, 16), b"hello\n");
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, 5, lock, 0, 0, 0]), 0, "F_GETLK");
    assert_eq!(
        at(&s, lock, 2),
        2i16.to_le_bytes(),
        "no lock is held: F_UNLCK"
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, 6, lock, 0, 0, 0]), 0, "F_SETLK");
    assert_eq!(ret(&mut s, nr::FLOCK, [fd, 2, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [fd, 999, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(ret(&mut s, nr::FCNTL, [40, 1, 0, 0, 0, 0]), -errno::EBADF);
    assert_eq!(ret(&mut s, nr::FADVISE64, [fd, 0, 0, 2, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::FADVISE64, [1, 0, 0, 2, 0, 0]),
        -errno::ESPIPE
    );
}

#[test]
fn statx_gives_what_newfstatat_gives() {
    let mut rig = Rig::new();
    let (readme, missing, sx, st) = (
        rig.path("/README.md"),
        rig.path("/nope"),
        rig.area(256),
        rig.area(STAT_SIZE),
    );
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, readme, st, 0, 0, 0]),
        0
    );
    let stat = at(&s, st, STAT_SIZE);
    assert_eq!(
        ret(&mut s, nr::STATX, [AT_FDCWD, readme, 0, 0x7ff, sx, 0]),
        0
    );
    let x = at(&s, sx, 256);
    assert_eq!(u32_at(&x, 0), 0x7ff, "the basic stats");
    assert_eq!(u16::from_le_bytes([x[28], x[29]]) as u32, S_IFREG | 0o644);
    assert_eq!(u64_at(&x, 32), u64_at(&stat, 8), "the inode");
    assert_eq!(u64_at(&x, 40), 6, "the size");
    assert_eq!(u64_at(&x, 112), u64_at(&stat, 88), "the modification time");
    assert_eq!(
        ret(&mut s, nr::STATX, [AT_FDCWD, missing, 0, 0x7ff, sx, 0]),
        -errno::ENOENT
    );
    assert_eq!(
        ret(&mut s, nr::STATX, [AT_FDCWD, readme, 0x1, 0x7ff, sx, 0]),
        -errno::EINVAL
    );
}

#[test]
fn statfs_and_the_extended_attributes_of_a_sealed_world() {
    let mut rig = Rig::new();
    let (root, missing, name, buf) = (
        rig.path("/"),
        rig.path("/nope"),
        rig.path("user.x"),
        rig.area(120),
    );
    let readme = rig.path("/README.md");
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::STATFS, [root, buf, 0, 0, 0, 0]), 0);
    let f = at(&s, buf, 120);
    assert_eq!(u64_at(&f, 0), 0xE0F5_E1E2, "a read-only image");
    assert_eq!(u64_at(&f, 80) & 1, 1, "ST_RDONLY");
    assert_eq!(
        ret(&mut s, nr::STATFS, [missing, buf, 0, 0, 0, 0]),
        -errno::ENOENT
    );
    assert_eq!(
        ret(&mut s, nr::GETXATTR, [readme, name, buf, 16, 0, 0]),
        -errno::ENODATA
    );
    assert_eq!(
        ret(&mut s, nr::LLISTXATTR, [readme, buf, 16, 0, 0, 0]),
        0,
        "no attributes"
    );
    assert_eq!(
        ret(&mut s, nr::LISTXATTR, [missing, buf, 16, 0, 0, 0]),
        -errno::ENOENT
    );
    assert_eq!(
        ret(&mut s, nr::SETXATTR, [readme, name, buf, 1, 0, 0]),
        -errno::EROFS
    );
    assert_eq!(
        ret(&mut s, nr::FGETXATTR, [40, name, buf, 16, 0, 0]),
        -errno::EBADF
    );
}
