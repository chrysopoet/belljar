//! `mmap` of a file, against a real carboy image: a read-only mapping of a large image
//! file is its bytes in the image; every other mapping of a file is a copy in the arena.

use std::sync::atomic::AtomicU64;

use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::heap::Heap;
use belljar_linux::{Memory, Sentry, SliceMemory, Step, errno, nr};
use belljar_testkit::image::FakeTree;

const PROGRAM_BASE: u64 = 0x4020_0000;
const ARENA: u64 = 4 << 20;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const O_DIRECTORY: u64 = 0o200000;
const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const PROT_EXEC: u64 = 4;
const MAP_SHARED: u64 = 0x01;
const MAP_PRIVATE: u64 = 0x02;
const MAP_FIXED: u64 = 0x10;
const PAGE: u64 = 4096;

fn big() -> Vec<u8> {
    (0..40_000u32).map(|i| (i % 251) as u8).collect()
}

fn image() -> Vec<u8> {
    let mut t = FakeTree::new();
    t.folder(b"a");
    t.file(b"a/big.bin", &big());
    t.file(b"a/small.txt", b"small file");
    belljar_testkit::image::image_of(&t, 1)
}

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
    table: Box<belljar_linux::Processes>,
}

impl Rig {
    fn new(image: Vec<u8>) -> Rig {
        let n = Image::open(&image).unwrap().number_space();
        let mut program = vec![0u8; ARENA as usize];
        for (i, p) in [&b"a/big.bin\0"[..], b"a/small.txt\0", b"a\0"]
            .iter()
            .enumerate()
        {
            program[i * 64..i * 64 + p.len()].copy_from_slice(p);
        }
        Rig {
            image,
            program,
            bits: (0..ReadSet::words_for(n).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
            table: Box::new(belljar_linux::Processes::NEW),
        }
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        // The paths sit in the first page; the arena starts after them.
        let heap = Heap::new(PROGRAM_BASE + (1 << 20), PROGRAM_BASE + ARENA).unwrap();
        Sentry::new(
            Image::open(&self.image).unwrap(),
            SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image),
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_heap(heap)
    }
}

fn ret(s: &mut Sentry<'_, SliceMemory<'_>>, n: u64, args: [u64; 6]) -> i64 {
    match s.syscall(n, args) {
        Step::Return(v) => v,
        other => panic!("call {n} gave {other:?}"),
    }
}

const BIG: u64 = PROGRAM_BASE;
const SMALL: u64 = PROGRAM_BASE + 64;
const FOLDER: u64 = PROGRAM_BASE + 128;

fn open(s: &mut Sentry<'_, SliceMemory<'_>>, path: u64, flags: u64) -> u64 {
    let fd = ret(s, nr::OPENAT, [AT_FDCWD, path, flags, 0, 0, 0]);
    assert!(fd >= 3, "open gave {fd}");
    fd as u64
}

fn mmap(
    s: &mut Sentry<'_, SliceMemory<'_>>,
    len: u64,
    prot: u64,
    flags: u64,
    fd: u64,
    off: u64,
) -> i64 {
    ret(s, nr::MMAP, [0, len, prot, flags, fd, off])
}

fn in_image(addr: i64, image: &[u8]) -> bool {
    (IMAGE_BASE..IMAGE_BASE + image.len() as u64).contains(&(addr as u64))
}

#[test]
fn a_read_only_mapping_of_a_large_file_is_its_bytes_in_the_image() {
    let mut r = Rig::new(image());
    let image_len = r.image.len();
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    for flags in [MAP_PRIVATE, MAP_SHARED] {
        let addr = mmap(&mut s, 40_000, PROT_READ, flags, fd, 0);
        assert!(addr > 0 && (addr as u64).is_multiple_of(PAGE));
        let image = s.memory().bytes(IMAGE_BASE, image_len).unwrap().to_vec();
        assert!(
            in_image(addr, &image),
            "no copy: the address is in the image"
        );
        let mapped = s.memory().bytes(addr as u64, 40_960).unwrap();
        assert_eq!(&mapped[..40_000], &big()[..]);
        assert!(
            mapped[40_000..].iter().all(|&b| b == 0),
            "the rest of the last page is zero"
        );
        // From an offset: the same bytes, a page on.
        let at = mmap(&mut s, 8192, PROT_READ, flags, fd, 2 * PAGE);
        assert_eq!(at, addr + 2 * PAGE as i64);
        assert_eq!(ret(&mut s, nr::MUNMAP, [at as u64, 8192, 0, 0, 0, 0]), 0);
        assert_eq!(
            ret(&mut s, nr::MADVISE, [addr as u64, 40_000, 4, 0, 0, 0]),
            0
        );
        assert_eq!(
            ret(
                &mut s,
                nr::MPROTECT,
                [addr as u64, 40_000, PROT_READ, 0, 0, 0]
            ),
            0
        );
        assert_eq!(
            ret(
                &mut s,
                nr::MPROTECT,
                [addr as u64, 40_000, PROT_READ | PROT_WRITE, 0, 0, 0]
            ),
            -errno::ENOSYS
        );
    }
    let number = Image::open(&image())
        .unwrap()
        .find(b"a/big.bin")
        .unwrap()
        .unwrap()
        .number();
    assert!(
        s.reads().contains(number),
        "the mapped file is in the read set"
    );
}

#[test]
fn a_mapping_that_cannot_be_the_image_is_a_copy() {
    let mut r = Rig::new(image());
    let image_len = r.image.len();
    let mut s = r.sentry();
    let image = s.memory().bytes(IMAGE_BASE, image_len).unwrap().to_vec();
    let fd = open(&mut s, BIG, 0);
    // Writable: a copy the program may change.
    let w = mmap(&mut s, 40_000, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    assert!(w > 0 && !in_image(w, &image));
    assert_eq!(s.memory().bytes(w as u64, 40_000).unwrap(), &big()[..]);
    // Past the file's last page: a copy, zero past the end.
    let past = mmap(&mut s, 64 << 10, PROT_READ, MAP_PRIVATE, fd, 0);
    assert!(past > 0 && !in_image(past, &image));
    let bytes = s.memory().bytes(past as u64, 64 << 10).unwrap();
    assert_eq!(&bytes[..40_000], &big()[..]);
    assert!(bytes[40_000..].iter().all(|&b| b == 0));
    // A small file, packed with others: a copy.
    let small = open(&mut s, SMALL, 0);
    let m = mmap(&mut s, 10, PROT_READ, MAP_PRIVATE, small, 0);
    assert!(m > 0 && !in_image(m, &image));
    assert_eq!(
        s.memory().bytes(m as u64, 16).unwrap(),
        b"small file\0\0\0\0\0\0"
    );
}

#[test]
fn a_large_file_whose_last_page_is_not_zero_is_a_copy() {
    // An image made by an older carboy: the bytes after the file are another's.
    let mut bytes = image();
    let img = Image::open(&bytes).unwrap();
    let e = img.find(b"a/big.bin").unwrap().unwrap();
    let (_, off, len) = img.data_range(&e).unwrap();
    bytes[(off + len) as usize] = 0xee;
    let mut r = Rig::new(bytes);
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    let addr = mmap(&mut s, 40_000, PROT_READ, MAP_PRIVATE, fd, 0);
    assert!(addr > 0 && !((IMAGE_BASE..IMAGE_BASE + (1 << 30)).contains(&(addr as u64))));
    let mapped = s.memory().bytes(addr as u64, 40_960).unwrap();
    assert_eq!(&mapped[..40_000], &big()[..]);
    assert!(
        mapped[40_000..].iter().all(|&b| b == 0),
        "Linux's zeros, not the next bytes"
    );
}

#[test]
fn what_a_file_mapping_refuses_has_its_own_errno() {
    let mut r = Rig::new(image());
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    let folder = open(&mut s, FOLDER, O_DIRECTORY);
    assert_eq!(
        mmap(&mut s, 4096, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd, 0),
        -errno::ENOMEM,
        "a fixed address of 0 is outside the program's memory"
    );
    assert_eq!(
        mmap(&mut s, 4096, 8, MAP_PRIVATE, fd, 0),
        -errno::EINVAL,
        "a protection Linux does not have"
    );
    assert_eq!(
        mmap(&mut s, 4096, PROT_READ, MAP_PRIVATE, folder, 0),
        -errno::ENODEV
    );
    assert_eq!(
        mmap(&mut s, 4096, PROT_READ, MAP_PRIVATE, 40, 0),
        -errno::EBADF
    );
    assert_eq!(
        mmap(&mut s, 0, PROT_READ, MAP_PRIVATE, fd, 0),
        -errno::EINVAL
    );
    assert_eq!(
        mmap(&mut s, 4096, PROT_READ, MAP_PRIVATE, fd, 100),
        -errno::EINVAL
    );
    assert_eq!(mmap(&mut s, 4096, PROT_READ, 0, fd, 0), -errno::EINVAL);
}

fn mmap_at(
    s: &mut Sentry<'_, SliceMemory<'_>>,
    addr: u64,
    len: u64,
    prot: u64,
    flags: u64,
    fd: u64,
    off: u64,
) -> i64 {
    ret(s, nr::MMAP, [addr, len, prot, flags, fd, off])
}

/// A dynamic loader's mappings: code mapped to run is the image's bytes in place; a
/// fixed mapping in the arena is a copy at that address; a fixed mapping where the image shows
/// those bytes is that mapping; a fixed mapping elsewhere in the image is refused.
#[test]
fn a_loaders_fixed_and_runnable_mappings() {
    let mut r = Rig::new(image());
    let image_len = r.image.len();
    let mut s = r.sentry();
    let image = s.memory().bytes(IMAGE_BASE, image_len).unwrap().to_vec();
    let fd = open(&mut s, BIG, 0);
    let code = mmap(&mut s, 40_000, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0);
    assert!(
        in_image(code, &image),
        "code runs from the image, with no copy"
    );
    // Fixed where the image already shows the bytes: the same address, nothing copied.
    let again = mmap_at(
        &mut s,
        code as u64,
        8192,
        PROT_READ | PROT_EXEC,
        MAP_PRIVATE | MAP_FIXED,
        fd,
        0,
    );
    assert_eq!(again, code);
    // Fixed in the image at other bytes: the image cannot hold them.
    let other = mmap_at(
        &mut s,
        code as u64,
        4096,
        PROT_READ,
        MAP_PRIVATE | MAP_FIXED,
        fd,
        4096,
    );
    assert_eq!(other, -errno::ENOSYS);
    // Fixed in the arena: a copy of the file's bytes at that address, writable.
    let at = PROGRAM_BASE + (2 << 20);
    let copy = mmap_at(
        &mut s,
        at,
        8192,
        PROT_READ | PROT_WRITE,
        MAP_PRIVATE | MAP_FIXED,
        fd,
        4096,
    );
    assert_eq!(copy as u64, at);
    assert_eq!(
        s.memory().bytes(at, 8192).unwrap(),
        &big()[4096..4096 + 8192]
    );
    // A second fixed mapping over it replaces it.
    let over = mmap_at(&mut s, at, 4096, PROT_READ, MAP_PRIVATE | MAP_FIXED, fd, 0);
    assert_eq!(over as u64, at);
    assert_eq!(s.memory().bytes(at, 4096).unwrap(), &big()[..4096]);
    // MAP_FIXED_NOREPLACE over pages in use is EEXIST.
    let noreplace = mmap_at(&mut s, at, 4096, PROT_READ, MAP_PRIVATE | 0x10_0000, fd, 0);
    assert_eq!(noreplace, -errno::EEXIST);
}

/// A private mapping of an image file away from the image's own address names the image's pages
///: writable, longer than the file, or fixed in the arena. The slice memory copies
/// them, so the bytes show what the program reads, and its count shows they were named.
#[test]
fn a_private_mapping_away_from_the_image_names_the_images_pages() {
    let mut r = Rig::new(image());
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    let w = mmap(&mut s, 40_000, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    assert_eq!(s.memory().bytes(w as u64, 40_000).unwrap(), &big()[..]);
    assert_eq!(s.memory().image_maps(), 1, "writable and private: named");
    let past = mmap(&mut s, 64 << 10, PROT_READ, MAP_PRIVATE, fd, 4096);
    let bytes = s.memory().bytes(past as u64, 64 << 10).unwrap();
    assert_eq!(&bytes[..40_000 - 4096], &big()[4096..]);
    assert!(
        bytes[40_000 - 4096..].iter().all(|&b| b == 0),
        "zero past the end"
    );
    assert_eq!(s.memory().image_maps(), 2, "longer than the file: named");
    let at = PROGRAM_BASE + (2 << 20) + 4096;
    let fixed = mmap_at(
        &mut s,
        at,
        8192,
        PROT_READ,
        MAP_PRIVATE | MAP_FIXED,
        fd,
        8192,
    );
    assert_eq!(fixed as u64, at);
    assert_eq!(
        s.memory().bytes(at, 8192).unwrap(),
        &big()[8192..8192 + 8192]
    );
    assert_eq!(
        s.memory().image_maps(),
        3,
        "fixed at a shifted address: named"
    );
    // Past the file's last page there is nothing to name: the pages are zero.
    let beyond = mmap(&mut s, 4096, PROT_READ, MAP_PRIVATE, fd, 40_960);
    assert!(
        s.memory()
            .bytes(beyond as u64, 4096)
            .unwrap()
            .iter()
            .all(|&b| b == 0)
    );
    assert_eq!(s.memory().image_maps(), 3);
}

/// What cannot be named is copied, as before: a small file packed with others, and a file whose
/// last page is not zero. A shared writable mapping of a file opened to read alone is `EACCES`, as
/// on Linux: every file of a sealed world is.
#[test]
fn a_mapping_that_cannot_name_the_images_pages_is_a_copy() {
    let mut r = Rig::new(image());
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    assert_eq!(
        mmap(&mut s, 40_000, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0),
        -errno::EACCES
    );
    let small = open(&mut s, SMALL, 0);
    let m = mmap(&mut s, 10, PROT_READ | PROT_WRITE, MAP_PRIVATE, small, 0);
    assert_eq!(s.memory().bytes(m as u64, 10).unwrap(), b"small file");
    assert_eq!(s.memory().image_maps(), 0);

    let mut bytes = image();
    let img = Image::open(&bytes).unwrap();
    let e = img.find(b"a/big.bin").unwrap().unwrap();
    let (_, off, len) = img.data_range(&e).unwrap();
    bytes[(off + len) as usize] = 0xee;
    let mut r = Rig::new(bytes);
    let mut s = r.sentry();
    let fd = open(&mut s, BIG, 0);
    let w = mmap(&mut s, 40_000, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    let mapped = s.memory().bytes(w as u64, 40_960).unwrap();
    assert_eq!(&mapped[..40_000], &big()[..]);
    assert!(mapped[40_000..].iter().all(|&b| b == 0));
    assert_eq!(s.memory().image_maps(), 0);
}
