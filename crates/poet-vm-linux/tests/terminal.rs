//! A terminal the caller gives (ADR hku3): its calls go to the host, the foreground group is the
//! sentry's, and a signal from outside goes to that group. The memory is one slice with no host;
//! that the host answers on a terminal of its own is tested there.

mod rig;

use std::sync::atomic::{AtomicU64, Ordering};

use poet_vm_linux::{Memory, nr};
use rig::*;

const TCGETS: u64 = 0x5401;
const TIOCGPGRP: u64 = 0x540f;
const TIOCSPGRP: u64 = 0x5410;
const TIOCSCTTY: u64 = 0x540e;
const ENOTTY: i64 = 25;
const EPERM: i64 = 1;
const ENOSYS: i64 = 38;
const S_IFMT: u32 = 0o170000;
const ENOENT: i64 = 2;
const AT_FDCWD: u64 = -100i64 as u64;
const AT_EMPTY_PATH: u64 = 0x1000;
const O_RDWR: u64 = 2;
const STATX_BASIC_STATS: u64 = 0x7ff;

#[test]
fn a_terminal_link_sends_its_calls_to_the_host_and_keeps_the_foreground_group() {
    let mut rig = Rig::new();
    let stat = rig.put(&[0; 128]);
    let word = rig.put(&[0; 4]);
    let other = rig.put(&77i32.to_le_bytes());
    let first = rig.put(&1i32.to_le_bytes());
    let mut s = rig.sentry();
    s.on_thread(0);
    // Descriptor 0 is a terminal, 1 a pipe.
    s.with_standard_links(0b011, 0, 0b001);
    assert_eq!(ret(&mut s, nr::FSTAT, [0, stat, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(stat + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode & S_IFMT, 0o020000, "a terminal is a character device");
    // The terminal's settings are the host's: this memory has no host.
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TCGETS, stat, 0, 0, 0]), -ENOSYS);
    assert_eq!(ret(&mut s, nr::IOCTL, [1, TCGETS, stat, 0, 0, 0]), -ENOTTY);
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCSCTTY, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCGPGRP, word, 0, 0, 0]), 0);
    assert_eq!(s.memory().bytes(word, 4).unwrap(), 1i32.to_le_bytes());
    assert_eq!(
        ret(&mut s, nr::IOCTL, [0, TIOCSPGRP, other, 0, 0, 0]),
        -EPERM
    );
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCSPGRP, first, 0, 0, 0]), 0);
}

#[test]
fn a_signal_from_outside_goes_to_the_foreground_group_at_the_next_call() {
    let word = AtomicU64::new(0);
    let mut rig = Rig::new();
    let mut s = rig.sentry().with_outside_word(&word);
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due());
    word.fetch_or(1 << 2, Ordering::AcqRel);
    ret(&mut s, nr::GETPID, [0; 6]);
    assert_eq!(word.load(Ordering::Acquire), 0, "the signal was taken");
    assert!(
        s.signal_due(),
        "SIGINT is due to the foreground group's process"
    );
}

/// `st_dev`, `st_ino`, `st_mode` and `st_rdev` of a `struct stat` at `at`.
fn identity(
    s: &poet_vm_linux::Sentry<'_, poet_vm_linux::SliceMemory<'_>>,
    at: u64,
) -> (u64, u64, u32, u64) {
    let b = s.memory().bytes(at, 40).unwrap();
    let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().unwrap());
    (
        u64_at(0),
        u64_at(8),
        u32::from_le_bytes(b[16..20].try_into().unwrap()),
        u64_at(32),
    )
}

/// ADR peee: a terminal's descriptor links to `/dev/pts/0` under `/proc/self/fd`, the name's
/// `stat` is the descriptor's (so `ttyname` finds it), `/dev/tty` opens the terminal again, and
/// neither name is there once the process has no terminal open.
#[test]
fn a_terminal_is_named_dev_pts_0_and_its_name_is_its_descriptors() {
    let mut rig = Rig::new();
    let fd0 = rig.cstr(b"/proc/self/fd/0");
    let fd1 = rig.cstr(b"/proc/self/fd/1");
    let pts = rig.cstr(b"/dev/pts/0");
    let tty = rig.cstr(b"/dev/tty");
    let empty = rig.cstr(b"");
    let buf = rig.put(&[0; 64]);
    let by_fd = rig.put(&[0; 128]);
    let by_name = rig.put(&[0; 128]);
    let by_empty = rig.put(&[0; 128]);
    let statx = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    s.on_thread(0);
    s.with_standard_links(0b011, 0, 0b001);
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, fd0, buf, 64, 0, 0]),
        10
    );
    assert_eq!(s.memory().bytes(buf, 10).unwrap(), b"/dev/pts/0");
    assert_eq!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, fd0, buf, 4, 0, 0]),
        4,
        "cut to the size"
    );
    assert_ne!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, fd1, buf, 64, 0, 0]),
        10,
        "a pipe is not the terminal"
    );
    assert_eq!(ret(&mut s, nr::FSTAT, [0, by_fd, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, pts, by_name, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::NEWFSTATAT,
            [0, empty, by_empty, AT_EMPTY_PATH, 0, 0]
        ),
        0
    );
    let id = identity(&s, by_fd);
    assert_eq!(id, identity(&s, by_name), "the name is the descriptor's");
    assert_eq!(id, identity(&s, by_empty));
    assert_eq!(id.2 & S_IFMT, 0o020000, "a character device");
    assert_eq!(id.3, 136 << 8, "device 136:0, the first pseudo-terminal");
    assert_eq!(
        ret(
            &mut s,
            nr::STATX,
            [0, empty, AT_EMPTY_PATH, STATX_BASIC_STATS, statx, 0]
        ),
        0
    );
    let sx = s.memory().bytes(statx + 128, 8).unwrap();
    assert_eq!(
        sx,
        [136, 0, 0, 0, 0, 0, 0, 0],
        "statx gives the device's major and minor"
    );
    assert_eq!(ret(&mut s, nr::FACCESSAT, [AT_FDCWD, tty, 6, 0, 0, 0]), 0);
    // `/dev/tty` opens the terminal again: a descriptor whose calls go to it.
    let again = ret(&mut s, nr::OPENAT, [AT_FDCWD, tty, O_RDWR, 0, 0, 0]);
    assert!(again > 2, "{again}");
    assert_eq!(
        ret(&mut s, nr::FSTAT, [again as u64, by_name, 0, 0, 0, 0]),
        0
    );
    assert_eq!(identity(&s, by_name), id);
    assert_eq!(
        ret(&mut s, nr::IOCTL, [again as u64, TCGETS, by_name, 0, 0, 0]),
        -ENOSYS
    );
    // With the terminal closed, its names are the image's, which has none.
    assert_eq!(ret(&mut s, nr::CLOSE, [again as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [0, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, pts, by_name, 0, 0, 0]),
        -ENOENT
    );
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, tty, O_RDWR, 0, 0, 0]),
        -ENOENT
    );
    assert_ne!(
        ret(&mut s, nr::READLINKAT, [AT_FDCWD, fd0, buf, 64, 0, 0]),
        10
    );
}

#[test]
fn guest_pty_open_unlock_io_termios_and_close_semantics() {
    const TIOCGPTN: u64 = 0x8004_5430;
    const TIOCSPTLCK: u64 = 0x4004_5431;
    const TIOCGPTLCK: u64 = 0x8004_5439;
    const TIOCGPTPEER: u64 = 0x5441;
    const TCSETS: u64 = 0x5402;
    const TCGETS2: u64 = 0x802c_542a;
    const TIOCGWINSZ: u64 = 0x5413;
    const TIOCSWINSZ: u64 = 0x5414;
    const FIONREAD: u64 = 0x541b;
    const EIO: i64 = 5;
    const DEVPTS_SUPER_MAGIC: u64 = 0x1cd1;

    let mut rig = Rig::new();
    let ptmx = rig.cstr(b"/dev/ptmx");
    let pts1 = rig.cstr(b"/dev/pts/1");
    let pts_dir = rig.cstr(b"/dev/pts");
    let n_buf = rig.put(&0i32.to_le_bytes());
    let zero = rig.put(&0i32.to_le_bytes());
    let termios = rig.put(&[0u8; 44]);
    let winsize = rig.put(&[0u8; 8]);
    let new_winsize = rig.put(&[40u16, 120u16, 0, 0].map(u16::to_le_bytes).concat());
    let stat_m = rig.put(&[0u8; 128]);
    let stat_s = rig.put(&[0u8; 128]);
    let stat_name = rig.put(&[0u8; 128]);
    let statfs = rig.put(&[0u8; 120]);
    let tx = rig.put(b"hello-pty");
    let rx = rig.put(&[0u8; 32]);
    let link_buf = rig.put(&[0u8; 32]);
    let fd3_path = rig.cstr(b"/proc/self/fd/3");
    let fd4_path = rig.cstr(b"/proc/self/fd/4");

    let mut s = rig.sentry();
    s.on_thread(0);

    // Before opening /dev/ptmx, /dev/pts/1 does not exist.
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, pts1, stat_name, 0, 0, 0]),
        -ENOENT
    );

    // Open master via /dev/ptmx.
    let master = ret(&mut s, nr::OPENAT, [AT_FDCWD, ptmx, O_RDWR, 0, 0, 0]);
    assert_eq!(master, 3);
    assert_eq!(
        ret(&mut s, nr::IOCTL, [master as u64, TIOCGPTN, n_buf, 0, 0, 0]),
        0
    );
    assert_eq!(s.memory().bytes(n_buf, 4).unwrap(), 1i32.to_le_bytes());

    // Slave starts locked: opening /dev/pts/1 returns -EIO until TIOCSPTLCK(0).
    assert_eq!(
        ret(
            &mut s,
            nr::IOCTL,
            [master as u64, TIOCGPTLCK, n_buf, 0, 0, 0]
        ),
        0
    );
    assert_eq!(s.memory().bytes(n_buf, 4).unwrap(), 1i32.to_le_bytes());
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, pts1, O_RDWR, 0, 0, 0]),
        -EIO
    );
    assert_eq!(
        ret(
            &mut s,
            nr::IOCTL,
            [master as u64, TIOCSPTLCK, zero, 0, 0, 0]
        ),
        0
    );

    // Open slave via /dev/pts/1.
    let slave = ret(&mut s, nr::OPENAT, [AT_FDCWD, pts1, O_RDWR, 0, 0, 0]);
    assert_eq!(slave, 4);

    // stat, statfs (DEVPTS_SUPER_MAGIC), fchmod/fchown, and /proc/self/fd links.
    assert_eq!(
        ret(&mut s, nr::FSTAT, [master as u64, stat_m, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FSTAT, [slave as u64, stat_s, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, pts1, stat_name, 0, 0, 0]),
        0
    );
    assert_eq!(identity(&s, stat_s), identity(&s, stat_name));
    assert_eq!(identity(&s, stat_s).3, (136 << 8) | 1);
    assert_eq!(ret(&mut s, nr::STATFS, [pts_dir, statfs, 0, 0, 0, 0]), 0);
    assert_eq!(
        u64::from_le_bytes(s.memory().bytes(statfs, 8).unwrap().try_into().unwrap()),
        DEVPTS_SUPER_MAGIC
    );
    assert_eq!(
        ret(&mut s, nr::FSTATFS, [slave as u64, statfs, 0, 0, 0, 0]),
        0
    );
    assert_eq!(
        u64::from_le_bytes(s.memory().bytes(statfs, 8).unwrap().try_into().unwrap()),
        DEVPTS_SUPER_MAGIC
    );
    assert_eq!(
        ret(&mut s, nr::FCHMOD, [slave as u64, 0o620, 0, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::FCHOWN, [slave as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(
            &mut s,
            nr::READLINKAT,
            [AT_FDCWD, fd3_path, link_buf, 32, 0, 0]
        ),
        9
    );
    assert_eq!(s.memory().bytes(link_buf, 9).unwrap(), b"/dev/ptmx");
    assert_eq!(
        ret(
            &mut s,
            nr::READLINKAT,
            [AT_FDCWD, fd4_path, link_buf, 32, 0, 0]
        ),
        10
    );
    assert_eq!(s.memory().bytes(link_buf, 10).unwrap(), b"/dev/pts/1");

    // termios & winsize shared across master and slave.
    assert_eq!(
        ret(&mut s, nr::IOCTL, [slave as u64, TCGETS2, termios, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::IOCTL, [master as u64, TCSETS, termios, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::IOCTL,
            [master as u64, TIOCSWINSZ, new_winsize, 0, 0, 0]
        ),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::IOCTL,
            [slave as u64, TIOCGWINSZ, winsize, 0, 0, 0]
        ),
        0
    );
    assert_eq!(s.memory().bytes(winsize, 4).unwrap(), [40, 0, 120, 0]);

    // Master -> slave and slave -> master data flow + FIONREAD.
    assert_eq!(ret(&mut s, nr::WRITE, [master as u64, tx, 9, 0, 0, 0]), 9);
    assert_eq!(
        ret(&mut s, nr::IOCTL, [slave as u64, FIONREAD, n_buf, 0, 0, 0]),
        0
    );
    assert_eq!(s.memory().bytes(n_buf, 4).unwrap(), 9u32.to_le_bytes());
    assert_eq!(ret(&mut s, nr::READ, [slave as u64, rx, 32, 0, 0, 0]), 9);
    assert_eq!(s.memory().bytes(rx, 9).unwrap(), b"hello-pty");

    assert_eq!(ret(&mut s, nr::WRITE, [slave as u64, tx, 5, 0, 0, 0]), 5);
    assert_eq!(ret(&mut s, nr::CLOSE, [slave as u64, 0, 0, 0, 0, 0]), 0);
    // Master drains buffered bytes written before slave closed, then gets -EIO.
    assert_eq!(ret(&mut s, nr::READ, [master as u64, rx, 32, 0, 0, 0]), 5);
    assert_eq!(s.memory().bytes(rx, 5).unwrap(), b"hello");
    assert_eq!(
        ret(&mut s, nr::READ, [master as u64, rx, 32, 0, 0, 0]),
        -EIO
    );

    // Re-open slave via TIOCGPTPEER while master is still open and verify data flows again.
    let peer = ret(
        &mut s,
        nr::IOCTL,
        [master as u64, TIOCGPTPEER, O_RDWR, 0, 0, 0],
    );
    assert!(peer >= 0, "TIOCGPTPEER failed: {peer}");
    assert_eq!(ret(&mut s, nr::WRITE, [peer as u64, tx, 4, 0, 0, 0]), 4);
    assert_eq!(ret(&mut s, nr::READ, [master as u64, rx, 32, 0, 0, 0]), 4);
    assert_eq!(s.memory().bytes(rx, 4).unwrap(), b"hell");

    // Closing master first yields EOF on slave read and -EIO on slave write; closing slave frees slot.
    assert_eq!(ret(&mut s, nr::CLOSE, [master as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::READ, [peer as u64, rx, 32, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::WRITE, [peer as u64, tx, 4, 0, 0, 0]), -EIO);
    assert_eq!(ret(&mut s, nr::CLOSE, [peer as u64, 0, 0, 0, 0, 0]), 0);

    // Verify zero slot/pipe leak across 24 sequential open/close cycles (> MAX_PTYS = 16).
    for _ in 0..24 {
        let m = ret(&mut s, nr::OPENAT, [AT_FDCWD, ptmx, O_RDWR, 0, 0, 0]);
        assert!(m >= 0, "PTY leak detected: {m}");
        assert_eq!(ret(&mut s, nr::CLOSE, [m as u64, 0, 0, 0, 0, 0]), 0);
    }
}
