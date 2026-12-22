//! The files of `/proc` about the machine and its processes, read
//! through a descriptor in pieces, with Linux's answers to the other calls on them.

mod rig;

use belljar_linux::{Memory, Sentry, SliceMemory, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const O_RDWR: u64 = 2;

#[test]
fn proc_lists_only_guest_pids_and_opens_their_files_relative_to_directories() {
    let mut rig = Rig::new();
    let root = rig.cstr(b"/proc");
    let pid = rig.cstr(b"1");
    let comm = rig.cstr(b"comm");
    let stat = rig.cstr(b"/proc/self/stat");
    let uptime = rig.cstr(b"/proc/uptime");
    let arg = rig.cstr(b"/bin/bash");
    let sp = rig.put(&[1u64.to_le_bytes(), arg.to_le_bytes()].concat());
    let buf = rig.put(&[0; 512]);
    let mut s = rig.sentry().with_cpus(4);
    s.initial_program_name(sp);
    s.at(24_000_000 * 3);
    let dir = ret(&mut s, nr::OPENAT, [AT_FDCWD, root, 0, 0, 0, 0]) as u64;
    assert_eq!(
        ret(&mut s, nr::READ, [dir, buf, 1, 0, 0, 0]),
        -errno::EISDIR
    );
    let mut names = Vec::new();
    loop {
        let n = ret(&mut s, nr::GETDENTS64, [dir, buf, 32, 0, 0, 0]);
        if n == 0 {
            break;
        }
        assert!((24..=32).contains(&n));
        let record = s.memory().bytes(buf, n as usize).unwrap();
        names.push(record[19..].split(|&c| c == 0).next().unwrap().to_vec());
    }
    assert_eq!(
        names,
        [
            b".".as_slice(),
            b"..",
            b"stat",
            b"cpuinfo",
            b"meminfo",
            b"uptime",
            b"1"
        ]
    );
    let task = ret(&mut s, nr::OPENAT, [dir, pid, 0, 0, 0, 0]) as u64;
    let fd = ret(&mut s, nr::OPENAT, [task, comm, 0, 0, 0, 0]) as u64;
    assert_eq!(read_all(&mut s, fd, buf, 2), "bash\n");
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, stat, 0, 0, 0, 0]) as u64;
    let text = read_all(&mut s, fd, buf, 7);
    assert!(text.starts_with("1 (bash) R 0 1 1 "));
    assert_eq!(text.split_whitespace().count(), 52);
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, uptime, 0, 0, 0, 0]) as u64;
    assert_eq!(read_all(&mut s, fd, buf, 3), "3.00 12.00\n");
}

fn read_all(s: &mut S<'_>, fd: u64, buf: u64, piece: u64) -> String {
    let mut text = Vec::new();
    loop {
        let n = ret(s, nr::READ, [fd, buf, piece, 0, 0, 0]);
        assert!(n >= 0, "read: {n}");
        if n == 0 {
            break;
        }
        text.extend_from_slice(s.memory().bytes(buf, n as usize).unwrap());
    }
    String::from_utf8(text).unwrap()
}

#[test]
fn proc_stat_and_cpuinfo_name_each_processor_of_the_world() {
    let mut rig = Rig::new();
    let stat = rig.cstr(b"/proc/stat");
    let cpuinfo = rig.cstr(b"/proc/cpuinfo");
    let buf = rig.put(&[0; 4096]);
    let mut s = rig.sentry().with_cpus(4);
    s.at(24_000_000 * 3);
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, stat, O_RDONLY, 0, 0, 0]) as u64;
    // Read seven bytes at a time, as a small buffer would.
    let text = read_all(&mut s, fd, buf, 7);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0], "cpu  0 0 0 1200 0 0 0 0 0 0",
        "4 processors idle for 3 s"
    );
    assert_eq!(lines[1], "cpu0 0 0 0 300 0 0 0 0 0 0");
    assert_eq!(lines[4], "cpu3 0 0 0 300 0 0 0 0 0 0");
    assert!(lines[5].starts_with("intr "), "{text}");
    assert!(text.contains("\nbtime 1700000000\n"), "{text}");
    // From the start again, and with pread.
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::READ, [fd, buf, 4, 0, 0, 0]), 4);
    assert_eq!(s.memory().bytes(buf, 4).unwrap(), b"cpu ");
    assert_eq!(ret(&mut s, nr::PREAD64, [fd, buf, 4, 5, 0, 0]), 4);
    assert_eq!(s.memory().bytes(buf, 4).unwrap(), b"0 0 ");
    assert_eq!(ret(&mut s, nr::LSEEK, [fd, 0, 2, 0, 0, 0]), -errno::EINVAL);
    assert_eq!(ret(&mut s, nr::WRITE, [fd, buf, 1, 0, 0, 0]), -errno::EBADF);
    assert_eq!(ret(&mut s, nr::FSTAT, [fd, buf, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(buf + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode, 0o100444, "a regular file anyone may read");
    assert_eq!(ret(&mut s, nr::CLOSE, [fd, 0, 0, 0, 0, 0]), 0);

    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, cpuinfo, O_RDONLY, 0, 0, 0]) as u64;
    let text = read_all(&mut s, fd, buf, 4096);
    assert_eq!(text.matches("processor\t: ").count(), 4, "{text}");
    assert!(text.contains("CPU part\t: 0x000\n"));
}

#[test]
fn the_files_of_proc_are_read_only_and_other_paths_are_not_made() {
    let mut rig = Rig::new();
    let stat = rig.cstr(b"/proc/stat");
    let other = rig.cstr(b"/proc/vmstat");
    let buf = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, stat, O_RDWR, 0, 0, 0]),
        -errno::EACCES
    );
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, stat, 0o200000, 0, 0, 0]),
        -errno::ENOTDIR
    );
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, stat, buf, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::FACCESSAT, [AT_FDCWD, stat, 4, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::FACCESSAT, [AT_FDCWD, stat, 2, 0, 0, 0]),
        -errno::EACCES
    );
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, other, O_RDONLY, 0, 0, 0]),
        -errno::ENOENT,
        "a file the sentry does not make is the image's, which has none"
    );
}
