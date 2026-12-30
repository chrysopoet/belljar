//! inotify: instances, watches by entry number, and the events of the world's own
//! changes, against a real carboy image and layer in memory.

use std::sync::atomic::AtomicU64;

use belljar_image::layer::{Capacity, Layer, LayerLayout};
use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::{
    Clock, INOTIFY_AREA, INOTIFY_INSTANCES, INOTIFY_QUEUE, LayerZone, Memory, Sentry, SliceMemory,
    Step, errno, nr,
};
use belljar_testkit::image::FakeTree;

const PROGRAM_BASE: u64 = 0x4020_0000;
const PROGRAM_SIZE: usize = 0x20_0000;
const IMAGE_BASE: u64 = 0x8000_0000;
const AT_FDCWD: u64 = (-100i64) as u64;
const O_WRONLY: u64 = 1;
const O_CREAT: u64 = 0o100;
const O_TRUNC: u64 = 0o1000;
const O_NONBLOCK: u64 = 0o4000;
const O_CLOEXEC: u64 = 0o2000000;
const AT_REMOVEDIR: u64 = 0x200;
const F_GETFD: u64 = 1;
const F_GETFL: u64 = 3;
const FIONREAD: u64 = 0x541B;
const EMFILE: i64 = 24;

const IN_MODIFY: u32 = 0x2;
const IN_ATTRIB: u32 = 0x4;
const IN_CLOSE_WRITE: u32 = 0x8;
const IN_MOVED_FROM: u32 = 0x40;
const IN_MOVED_TO: u32 = 0x80;
const IN_CREATE: u32 = 0x100;
const IN_DELETE: u32 = 0x200;
const IN_DELETE_SELF: u32 = 0x400;
const IN_MOVE_SELF: u32 = 0x800;
const IN_Q_OVERFLOW: u32 = 0x4000;
const IN_IGNORED: u32 = 0x8000;
const IN_ONLYDIR: u32 = 0x0100_0000;
const IN_DONT_FOLLOW: u32 = 0x0200_0000;
const IN_MASK_CREATE: u32 = 0x1000_0000;
const IN_MASK_ADD: u32 = 0x2000_0000;
const IN_ISDIR: u32 = 0x4000_0000;
const IN_ONESHOT: u32 = 0x8000_0000;
const IN_ALL: u32 = 0xfff;

const EPOLL_CTL_ADD: u64 = 1;
const EPOLLIN: u32 = 0x1;

fn tree(files: usize) -> FakeTree {
    let mut t = FakeTree::new();
    t.file(b"README.md", b"hello\n");
    t.folder(b"src");
    t.file(b"src/main.rs", b"fn main() {}\n");
    t.symlink(b"link", b"src");
    t.folder(b"many");
    for i in 0..files {
        t.file(format!("many/f{i}").as_bytes(), b"x");
    }
    t
}

fn capacity() -> Capacity {
    Capacity {
        entries: 4096,
        path_bytes: 1 << 17,
        extents: 256,
        data_pages: 512,
    }
}

struct Rig {
    image: Vec<u8>,
    program: Vec<u8>,
    layer: Vec<u8>,
    paths: Vec<u8>,
    watches: Vec<u8>,
    cursor: usize,
    bits: Vec<AtomicU64>,
    misses: Vec<AtomicU64>,
    table: Box<belljar_linux::Processes>,
}

impl Rig {
    fn new() -> Rig {
        Rig::of(0)
    }

    fn of(files: usize) -> Rig {
        let image = belljar_testkit::image::image_of(&tree(files), 1);
        let img = Image::open(&image).expect("image");
        let space = img.number_space();
        let mut layer = vec![0u8; LayerLayout::new(capacity()).unwrap().total as usize];
        Layer::new(&mut layer, &img, capacity(), 1 << 20).expect("layer");
        Rig {
            image,
            program: vec![0u8; PROGRAM_SIZE],
            layer,
            paths: vec![0u8; LayerZone::PATHS_LEN],
            watches: vec![0u8; INOTIFY_AREA],
            cursor: 0x100,
            bits: (0..ReadSet::words_for(space).max(1))
                .map(|_| AtomicU64::new(0))
                .collect(),
            misses: (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect(),
            table: Box::new(belljar_linux::Processes::NEW),
        }
    }

    fn path(&mut self, s: &str) -> u64 {
        let at = self.cursor;
        self.program[at..at + s.len()].copy_from_slice(s.as_bytes());
        self.program[at + s.len()] = 0;
        self.cursor = (at + s.len() + 16) & !15;
        PROGRAM_BASE + at as u64
    }

    fn area(&mut self, len: usize) -> u64 {
        let at = self.cursor;
        self.cursor = (at + len + 15) & !15;
        PROGRAM_BASE + at as u64
    }

    fn clock() -> Clock {
        Clock {
            epoch_ns: 1_700_000_000_000_000_000,
            start: 0,
            frequency: 24_000_000,
        }
    }

    fn sentry(&mut self) -> Sentry<'_, SliceMemory<'_>> {
        let mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image)
            .with_watch_area(&mut self.watches);
        let zone = LayerZone {
            mem: &mut self.layer,
            budget: 1 << 20,
            paths: &mut self.paths,
        };
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_layer(zone)
        .with_clock(Rig::clock())
    }

    /// The same image with no layer, and no watch area unless `area`.
    fn sealed(&mut self, area: bool) -> Sentry<'_, SliceMemory<'_>> {
        let mut mem = SliceMemory::new(PROGRAM_BASE, &mut self.program, IMAGE_BASE, &self.image);
        if area {
            mem = mem.with_watch_area(&mut self.watches);
        }
        Sentry::new(
            Image::open(&self.image).expect("image"),
            mem,
            ReadSet::new(&self.bits, &self.misses),
            &mut self.table,
        )
        .with_clock(Rig::clock())
    }
}

type S<'a> = Sentry<'a, SliceMemory<'a>>;

fn ret(s: &mut S<'_>, nr: u64, a: [u64; 6]) -> i64 {
    match s.syscall(nr, a) {
        Step::Return(v) => v,
        other => panic!("call {nr} gave {other:?}, not an answer"),
    }
}

fn init(s: &mut S<'_>) -> u64 {
    let fd = ret(s, nr::INOTIFY_INIT1, [O_NONBLOCK, 0, 0, 0, 0, 0]);
    assert!(fd >= 3, "inotify_init1 gave {fd}");
    fd as u64
}

fn watch(s: &mut S<'_>, fd: u64, path: u64, mask: u32) -> i64 {
    ret(
        s,
        nr::INOTIFY_ADD_WATCH,
        [fd, path, u64::from(mask), 0, 0, 0],
    )
}

/// One event as read: `wd`, `mask`, `cookie`, and the name without its padding.
#[derive(Debug, PartialEq, Eq)]
struct Ev {
    wd: i32,
    mask: u32,
    cookie: u32,
    name: String,
}

fn ev(wd: i64, mask: u32, name: &str) -> Ev {
    Ev {
        wd: wd as i32,
        mask,
        cookie: 0,
        name: name.into(),
    }
}

/// Reads every event waiting, through a buffer of `len` bytes at `buf`.
fn events(s: &mut S<'_>, fd: u64, buf: u64, len: usize) -> Vec<Ev> {
    let n = ret(s, nr::READ, [fd, buf, len as u64, 0, 0, 0]);
    if n == -errno::EAGAIN {
        return Vec::new();
    }
    assert!(n > 0, "read gave {n}");
    let bytes = s.memory().bytes(buf, n as usize).unwrap().to_vec();
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let u = |o: usize| u32::from_le_bytes(bytes[at + o..at + o + 4].try_into().unwrap());
        let len = u(12) as usize;
        assert_eq!(len % 16, 0, "a name is padded to 16 bytes");
        let raw = &bytes[at + 16..at + 16 + len];
        let name = raw.split(|&b| b == 0).next().unwrap_or_default();
        out.push(Ev {
            wd: u(0) as i32,
            mask: u(4),
            cookie: u(8),
            name: String::from_utf8(name.to_vec()).unwrap(),
        });
        at += 16 + len;
    }
    out
}

fn create(s: &mut S<'_>, path: u64) -> u64 {
    let fd = ret(
        s,
        nr::OPENAT,
        [AT_FDCWD, path, O_WRONLY | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 3, "made the file: {fd}");
    fd as u64
}

fn close(s: &mut S<'_>, fd: u64) {
    assert_eq!(ret(s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn an_instance_takes_its_flags_and_has_a_limit() {
    let mut r = Rig::new();
    let mut s = r.sentry();
    assert_eq!(
        ret(&mut s, nr::INOTIFY_INIT1, [1, 0, 0, 0, 0, 0]),
        -errno::EINVAL
    );
    let fd = ret(
        &mut s,
        nr::INOTIFY_INIT1,
        [O_NONBLOCK | O_CLOEXEC, 0, 0, 0, 0, 0],
    ) as u64;
    assert_eq!(ret(&mut s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(
        ret(&mut s, nr::FCNTL, [fd, F_GETFL, 0, 0, 0, 0]) as u64 & O_NONBLOCK,
        O_NONBLOCK
    );
    for _ in 1..INOTIFY_INSTANCES {
        init(&mut s);
    }
    assert_eq!(ret(&mut s, nr::INOTIFY_INIT1, [0, 0, 0, 0, 0, 0]), -EMFILE);
    close(&mut s, fd);
    init(&mut s);
}

#[test]
fn a_memory_with_no_area_refuses_an_instance_and_a_world_with_no_layer_watches_the_image() {
    let mut r = Rig::new();
    let src = r.path("src");
    {
        let mut s = r.sealed(false);
        assert_eq!(
            ret(&mut s, nr::INOTIFY_INIT1, [0, 0, 0, 0, 0, 0]),
            -errno::ENOMEM
        );
    }
    let mut s = r.sealed(true);
    let fd = init(&mut s);
    assert_eq!(watch(&mut s, fd, src, IN_ALL), 1);
}

#[test]
fn a_file_made_written_and_closed_in_a_watched_folder() {
    let mut r = Rig::new();
    let (src, a, buf, data) = (
        r.path("src"),
        r.path("src/a.txt"),
        r.area(4096),
        r.path("abc"),
    );
    let mut s = r.sentry();
    let fd = init(&mut s);
    let wd = watch(&mut s, fd, src, IN_ALL);
    assert_eq!(wd, 1);
    let f = create(&mut s, a);
    // Two writes in a row make one event: the second merges with the first, not yet read.
    assert_eq!(ret(&mut s, nr::WRITE, [f, data, 3, 0, 0, 0]), 3);
    assert_eq!(ret(&mut s, nr::WRITE, [f, data, 3, 0, 0, 0]), 3);
    close(&mut s, f);
    assert_eq!(
        events(&mut s, fd, buf, 4096),
        [
            ev(wd, IN_CREATE, "a.txt"),
            ev(wd, IN_MODIFY, "a.txt"),
            ev(wd, IN_CLOSE_WRITE, "a.txt"),
        ]
    );
    assert_eq!(
        ret(&mut s, nr::READ, [fd, buf, 4096, 0, 0, 0]),
        -errno::EAGAIN
    );
}

#[test]
fn a_read_takes_whole_events_and_a_blocking_read_waits() {
    let mut r = Rig::new();
    let (src, a, b, buf) = (r.path("src"), r.path("src/a"), r.path("src/b"), r.area(64));
    let mut s = r.sentry();
    let fd = ret(&mut s, nr::INOTIFY_INIT1, [0, 0, 0, 0, 0, 0]) as u64;
    assert!(
        matches!(s.syscall(nr::READ, [fd, buf, 64, 0, 0, 0]), Step::Block(_)),
        "an empty instance without IN_NONBLOCK waits"
    );
    let wd = watch(&mut s, fd, src, IN_CREATE);
    let fa = create(&mut s, a);
    let fb = create(&mut s, b);
    let len = r_len(&mut s, fd, buf);
    assert_eq!(len, 64, "two events of 32 bytes");
    assert_eq!(
        ret(&mut s, nr::READ, [fd, buf, 31, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(events(&mut s, fd, buf, 40), [ev(wd, IN_CREATE, "a")]);
    assert_eq!(events(&mut s, fd, buf, 40), [ev(wd, IN_CREATE, "b")]);
    close(&mut s, fa);
    close(&mut s, fb);
}

/// The bytes waiting, from `FIONREAD`.
fn r_len(s: &mut S<'_>, fd: u64, at: u64) -> u32 {
    assert_eq!(ret(s, nr::IOCTL, [fd, FIONREAD, at, 0, 0, 0]), 0);
    u32::from_le_bytes(s.memory().bytes(at, 4).unwrap().try_into().unwrap())
}

#[test]
fn a_watched_file_sees_its_own_changes_and_its_removal_ends_the_watch() {
    let mut r = Rig::new();
    let (src, main, buf, data) = (
        r.path("src"),
        r.path("src/main.rs"),
        r.area(4096),
        r.path("x"),
    );
    let mut s = r.sentry();
    let fd = init(&mut s);
    let dir = watch(&mut s, fd, src, IN_DELETE);
    let file = watch(&mut s, fd, main, IN_ALL);
    let f = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, main, O_WRONLY | O_TRUNC, 0, 0, 0],
    ) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [f, data, 1, 0, 0, 0]), 1);
    close(&mut s, f);
    assert_eq!(
        ret(&mut s, nr::FCHMODAT, [AT_FDCWD, main, 0o600, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, main, 0, 0, 0, 0]), 0);
    assert_eq!(
        events(&mut s, fd, buf, 4096),
        [
            ev(file, IN_MODIFY, ""),
            ev(file, IN_CLOSE_WRITE, ""),
            ev(file, IN_ATTRIB, ""),
            ev(dir, IN_DELETE, "main.rs"),
            ev(file, IN_DELETE_SELF, ""),
            ev(file, IN_IGNORED, ""),
        ]
    );
    assert_eq!(
        ret(&mut s, nr::INOTIFY_RM_WATCH, [fd, file as u64, 0, 0, 0, 0]),
        -errno::EINVAL,
        "the watch ended"
    );
}

#[test]
fn a_rename_ties_its_two_events_and_a_watch_follows_the_entry() {
    let mut r = Rig::new();
    let (src, main, moved, buf, data) = (
        r.path("src"),
        r.path("src/main.rs"),
        r.path("moved.rs"),
        r.area(4096),
        r.path("x"),
    );
    let root = r.path(".");
    let mut s = r.sentry();
    let fd = init(&mut s);
    let dir = watch(&mut s, fd, src, IN_ALL);
    let top = watch(&mut s, fd, root, IN_MOVED_TO);
    let file = watch(&mut s, fd, main, IN_MOVE_SELF | IN_MODIFY);
    assert_eq!(
        ret(
            &mut s,
            nr::RENAMEAT,
            [AT_FDCWD, main, AT_FDCWD, moved, 0, 0]
        ),
        0
    );
    let f = ret(&mut s, nr::OPENAT, [AT_FDCWD, moved, O_WRONLY, 0, 0, 0]) as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [f, data, 1, 0, 0, 0]), 1);
    let got = events(&mut s, fd, buf, 4096);
    assert_eq!(got.len(), 4, "{got:?}");
    assert_eq!(
        (got[0].wd, got[0].mask, got[0].name.as_str()),
        (dir as i32, IN_MOVED_FROM, "main.rs")
    );
    assert_eq!(
        (got[1].wd, got[1].mask, got[1].name.as_str()),
        (top as i32, IN_MOVED_TO, "moved.rs")
    );
    assert!(
        got[0].cookie != 0 && got[0].cookie == got[1].cookie,
        "one cookie: {got:?}"
    );
    assert_eq!(got[2], ev(file, IN_MOVE_SELF, ""));
    assert_eq!(
        got[3],
        ev(file, IN_MODIFY, ""),
        "the watch follows the entry to its new name"
    );
    close(&mut s, f);
}

#[test]
fn a_folder_made_and_removed_says_it_is_a_folder() {
    let mut r = Rig::new();
    let (root, d, buf) = (r.path("."), r.path("new"), r.area(4096));
    let mut s = r.sentry();
    let fd = init(&mut s);
    let wd = watch(&mut s, fd, root, IN_CREATE | IN_DELETE);
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, d, 0o755, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, d, AT_REMOVEDIR, 0, 0, 0]),
        0
    );
    assert_eq!(
        events(&mut s, fd, buf, 4096),
        [
            ev(wd, IN_CREATE | IN_ISDIR, "new"),
            ev(wd, IN_DELETE | IN_ISDIR, "new"),
        ]
    );
}

#[test]
fn adding_a_watch_checks_its_mask_and_its_path() {
    let mut r = Rig::new();
    let (src, main, link, nothing) = (
        r.path("src"),
        r.path("src/main.rs"),
        r.path("link"),
        r.path("nothing"),
    );
    let mut s = r.sentry();
    let fd = init(&mut s);
    assert_eq!(watch(&mut s, fd, src, 0), -errno::EINVAL);
    assert_eq!(
        watch(&mut s, fd, src, IN_CREATE | IN_MASK_ADD | IN_MASK_CREATE),
        -errno::EINVAL
    );
    assert_eq!(watch(&mut s, fd, nothing, IN_ALL), -errno::ENOENT);
    assert_eq!(
        watch(&mut s, fd, main, IN_ALL | IN_ONLYDIR),
        -errno::ENOTDIR
    );
    let wd = watch(&mut s, fd, src, IN_CREATE);
    assert_eq!(
        watch(&mut s, fd, src, IN_DELETE | IN_MASK_ADD),
        wd,
        "the same entry"
    );
    assert_eq!(
        watch(&mut s, fd, link, IN_DELETE),
        wd,
        "through the symlink"
    );
    assert_eq!(
        watch(&mut s, fd, src, IN_DELETE | IN_MASK_CREATE),
        -errno::EEXIST
    );
    let own = watch(&mut s, fd, link, IN_ATTRIB | IN_DONT_FOLLOW);
    assert!(own > wd, "the symlink itself is another entry");
    let other = init(&mut s);
    assert_eq!(
        watch(&mut s, other, src, IN_CREATE),
        1,
        "wds count in each instance"
    );
    assert_eq!(
        ret(
            &mut s,
            nr::INOTIFY_ADD_WATCH,
            [0, src, u64::from(IN_ALL), 0, 0, 0]
        ),
        -errno::EINVAL,
        "not an instance"
    );
    assert_eq!(
        ret(
            &mut s,
            nr::INOTIFY_ADD_WATCH,
            [900, src, u64::from(IN_ALL), 0, 0, 0]
        ),
        -errno::EBADF
    );
}

#[test]
fn removing_a_watch_says_ignored_and_a_oneshot_ends_after_its_event() {
    let mut r = Rig::new();
    let (src, a, b, buf) = (
        r.path("src"),
        r.path("src/a"),
        r.path("src/b"),
        r.area(4096),
    );
    let mut s = r.sentry();
    let fd = init(&mut s);
    let wd = watch(&mut s, fd, src, IN_CREATE | IN_ONESHOT);
    let fa = create(&mut s, a);
    let fb = create(&mut s, b);
    assert_eq!(
        events(&mut s, fd, buf, 4096),
        [ev(wd, IN_CREATE, "a"), ev(wd, IN_IGNORED, "")]
    );
    let again = watch(&mut s, fd, src, IN_CREATE);
    assert_eq!(again, wd + 1);
    assert_eq!(
        ret(&mut s, nr::INOTIFY_RM_WATCH, [fd, again as u64, 0, 0, 0, 0]),
        0
    );
    assert_eq!(events(&mut s, fd, buf, 4096), [ev(again, IN_IGNORED, "")]);
    close(&mut s, fa);
    close(&mut s, fb);
}

#[test]
fn a_full_queue_ends_with_one_overflow() {
    let mut r = Rig::new();
    let src = r.path("src");
    let names: Vec<u64> = (0..INOTIFY_QUEUE / 32 + 10)
        .map(|i| r.path(&format!("src/n{i:05}")))
        .collect();
    let buf = r.area(INOTIFY_QUEUE);
    let mut s = r.sentry();
    let fd = init(&mut s);
    watch(&mut s, fd, src, IN_CREATE);
    for &n in &names {
        assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, n, 0o755, 0, 0, 0]), 0);
    }
    let got = events(&mut s, fd, buf, INOTIFY_QUEUE);
    let last = got.last().unwrap();
    assert_eq!((last.wd, last.mask), (-1, IN_Q_OVERFLOW));
    assert_eq!(got.iter().filter(|e| e.mask == IN_Q_OVERFLOW).count(), 1);
    assert!(got.len() < names.len());
}

#[test]
fn epoll_sees_an_instance_readable_once_it_holds_an_event() {
    let mut r = Rig::new();
    let (src, a, ev_buf) = (r.path("src"), r.path("src/a"), r.area(16));
    let mut s = r.sentry();
    let fd = init(&mut s);
    watch(&mut s, fd, src, IN_CREATE);
    let ep = ret(&mut s, nr::EPOLL_CREATE1, [0, 0, 0, 0, 0, 0]) as u64;
    s.memory_mut()
        .bytes_mut(ev_buf, 16)
        .unwrap()
        .copy_from_slice(&[EPOLLIN.to_le_bytes(), [0; 4], [7; 4], [0; 4]].concat());
    assert_eq!(
        ret(&mut s, nr::EPOLL_CTL, [ep, EPOLL_CTL_ADD, fd, ev_buf, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, [ep, ev_buf, 1, 0, 0, 0]), 0);
    let f = create(&mut s, a);
    assert_eq!(ret(&mut s, nr::EPOLL_PWAIT, [ep, ev_buf, 1, 0, 0, 0]), 1);
    let got = s.memory().bytes(ev_buf, 4).unwrap();
    assert_eq!(u32::from_le_bytes(got.try_into().unwrap()), EPOLLIN);
    close(&mut s, f);
}

#[test]
fn a_closed_instance_leaves_no_watch() {
    let mut r = Rig::new();
    let (src, a, buf) = (r.path("src"), r.path("src/a"), r.area(4096));
    let mut s = r.sentry();
    let fd = init(&mut s);
    watch(&mut s, fd, src, IN_CREATE);
    close(&mut s, fd);
    let f = create(&mut s, a);
    close(&mut s, f);
    let fd = init(&mut s);
    assert_eq!(watch(&mut s, fd, src, IN_CREATE), 1);
    assert!(events(&mut s, fd, buf, 4096).is_empty());
}

#[test]
fn a_world_has_8192_watches() {
    let files = 300;
    let mut r = Rig::of(files);
    let paths: Vec<u64> = (0..files).map(|i| r.path(&format!("many/f{i}"))).collect();
    let mut s = r.sentry();
    let fds: Vec<u64> = (0..28).map(|_| init(&mut s)).collect();
    let mut made = 0;
    'all: for &fd in &fds {
        for &p in &paths {
            let wd = watch(&mut s, fd, p, IN_MODIFY);
            if made == 8192 {
                assert_eq!(wd, -errno::ENOSPC);
                break 'all;
            }
            assert!(wd > 0, "watch {made} gave {wd}");
            made += 1;
        }
    }
    assert_eq!(made, 8192);
}

/// Random changes to a world with a layer, watched by random instances on random paths with
/// random masks: no panic, every answer is a result or an errno, and every read of an instance
/// gives whole records, each with a `wd` the instance gave (or -1 for an overflow), a padded
/// name, and a cookie only on a rename's two events.
#[test]
fn random_changes_under_random_watches_give_whole_valid_events() {
    use belljar_testkit::image::Cases;
    const PIECES: [&str; 9] = [
        "README.md",
        "src",
        "main.rs",
        "link",
        "many",
        "new",
        "d",
        ".",
        "..",
    ];
    let calls = [
        nr::INOTIFY_INIT1,
        nr::INOTIFY_ADD_WATCH,
        nr::INOTIFY_RM_WATCH,
        nr::OPENAT,
        nr::CLOSE,
        nr::WRITE,
        nr::PWRITE64,
        nr::FTRUNCATE,
        nr::MKDIRAT,
        nr::UNLINKAT,
        nr::RENAMEAT2,
        nr::SYMLINKAT,
        nr::FCHMOD,
        nr::FCHMODAT,
        nr::UTIMENSAT,
        nr::DUP,
    ];
    let mut seen = 0u32;
    for seed in 0..30u64 {
        let mut cases = Cases::new(seed);
        let mut r = Rig::of(4);
        let mut paths = Vec::new();
        for _ in 0..24 {
            let mut p = String::new();
            for i in 0..=cases.below(3) {
                if i > 0 {
                    p.push('/');
                }
                p.push_str(PIECES[cases.below(PIECES.len() as u64) as usize]);
            }
            paths.push(r.path(&p));
        }
        let buf = r.area(8 << 10);
        let mut s = r.sentry();
        // The instances' numbers, and the highest `wd` any instance gave.
        let mut instances: Vec<u64> = Vec::new();
        let mut top = 0i64;
        for _ in 0..1_500 {
            let call = calls[cases.below(calls.len() as u64) as usize];
            let path = paths[cases.below(paths.len() as u64) as usize];
            // Mostly an instance for the watch calls, so they reach the watches.
            let fd = match call {
                nr::INOTIFY_ADD_WATCH | nr::INOTIFY_RM_WATCH
                    if !instances.is_empty() && cases.below(4) != 0 =>
                {
                    instances[cases.below(instances.len() as u64) as usize]
                }
                _ => 3 + cases.below(8),
            };
            let args = match call {
                nr::INOTIFY_INIT1 => [
                    [0, O_NONBLOCK, O_CLOEXEC, 1][cases.below(4) as usize],
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
                nr::INOTIFY_ADD_WATCH => {
                    let mask = match cases.below(3) {
                        0 => IN_ALL,
                        1 => cases.number() as u32,
                        _ => {
                            (cases.number() as u32 & IN_ALL)
                                | if cases.below(4) == 0 { IN_ONESHOT } else { 0 }
                        }
                    };
                    [fd, path, u64::from(mask), 0, 0, 0]
                }
                nr::INOTIFY_RM_WATCH => [fd, cases.below(6), 0, 0, 0, 0],
                nr::OPENAT => [
                    AT_FDCWD,
                    path,
                    [O_WRONLY | O_CREAT, O_WRONLY | O_TRUNC, 0][cases.below(3) as usize],
                    0o644,
                    0,
                    0,
                ],
                nr::WRITE | nr::PWRITE64 => [fd, buf, cases.below(64), cases.below(1 << 16), 0, 0],
                nr::FTRUNCATE | nr::FCHMOD | nr::CLOSE | nr::DUP => {
                    [fd, cases.below(1 << 14), 0, 0, 0, 0]
                }
                nr::MKDIRAT | nr::FCHMODAT => [AT_FDCWD, path, 0o755, 0, 0, 0],
                nr::UNLINKAT => [AT_FDCWD, path, AT_REMOVEDIR * cases.below(2), 0, 0, 0],
                nr::RENAMEAT2 => [
                    AT_FDCWD,
                    path,
                    AT_FDCWD,
                    paths[cases.below(paths.len() as u64) as usize],
                    cases.below(2),
                    0,
                ],
                nr::SYMLINKAT => [
                    path,
                    AT_FDCWD,
                    paths[cases.below(paths.len() as u64) as usize],
                    0,
                    0,
                    0,
                ],
                _ => [AT_FDCWD, path, 0, 0, 0, 0],
            };
            match s.syscall(call, args) {
                Step::Return(v) => {
                    assert!(v >= 0 || -v <= 133, "seed {seed}: call {call} gave {v}");
                    // A number given again, or closed, no longer names the instance it did.
                    if matches!(call, nr::INOTIFY_INIT1 | nr::OPENAT | nr::DUP) && v >= 0 {
                        instances.retain(|&f| f != v as u64);
                    }
                    if call == nr::CLOSE && v == 0 {
                        instances.retain(|&f| f != fd);
                    }
                    if call == nr::INOTIFY_INIT1 && v >= 0 {
                        instances.push(v as u64);
                    }
                    if call == nr::INOTIFY_ADD_WATCH && v > 0 {
                        top = top.max(v);
                    }
                }
                Step::Spill { .. } => {}
                other => panic!("seed {seed}: call {call} gave {other:?}"),
            }
            // Now and then, read an instance with a buffer of a random size.
            if instances.is_empty() || cases.below(8) != 0 {
                continue;
            }
            let ifd = instances[cases.below(instances.len() as u64) as usize];
            let len = [16, 32, 64, 4096][cases.below(4) as usize];
            let n = match s.syscall(nr::READ, [ifd, buf, len, 0, 0, 0]) {
                Step::Return(n) => n,
                // A blocking instance with nothing queued waits, as Linux's does.
                Step::Block(_) => continue,
                other => panic!("seed {seed}: read gave {other:?}"),
            };
            if n < 0 {
                assert!(
                    [errno::EAGAIN, errno::EINVAL, errno::EBADF].contains(&-n),
                    "seed {seed}: read gave {n}"
                );
                continue;
            }
            let bytes = s.memory().bytes(buf, n as usize).unwrap().to_vec();
            let mut at = 0;
            while at < bytes.len() {
                let u =
                    |o: usize| u32::from_le_bytes(bytes[at + o..at + o + 4].try_into().unwrap());
                let (wd, mask, cookie, nlen) = (u(0) as i32, u(4), u(8), u(12) as usize);
                assert_eq!(nlen % 16, 0, "seed {seed}: a name padded to 16");
                assert!(
                    at + 16 + nlen <= bytes.len(),
                    "seed {seed}: a record cut short"
                );
                if wd == -1 {
                    assert_eq!(mask, IN_Q_OVERFLOW, "seed {seed}");
                } else {
                    assert!(
                        wd >= 1 && i64::from(wd) <= top,
                        "seed {seed}: wd {wd}, top {top}"
                    );
                }
                assert_ne!(mask, 0, "seed {seed}: an event with no mask");
                if cookie != 0 {
                    assert_ne!(
                        mask & (IN_MOVED_FROM | IN_MOVED_TO),
                        0,
                        "seed {seed}: a cookie on {mask:#x}"
                    );
                }
                at += 16 + nlen;
                seen += 1;
            }
        }
    }
    assert!(seen >= 300, "only {seen} events read over every seed");
}
