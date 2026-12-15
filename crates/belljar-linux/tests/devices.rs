//! The devices under `/dev` and the calls that must not be mistaken for calls on them.

mod rig;

use belljar_linux::{Memory, errno, nr};
use rig::*;

#[test]
fn a_device_on_descriptor_0_does_not_take_the_calls_that_start_with_an_address() {
    // `ld.so` maps a library with `mmap(NULL, ...)`: its first argument, 0, is not descriptor 0.
    let mut rig = Rig::new();
    let null = rig.cstr(b"/dev/null");
    let mut s = rig.sentry();
    let fd = ret(&mut s, nr::OPENAT, [AT_FDCWD, null, O_RDONLY, 0, 0, 0]);
    assert!(fd >= 3);
    assert_eq!(ret(&mut s, nr::DUP3, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    let anon = 0x22; // MAP_PRIVATE | MAP_ANONYMOUS
    let mapped = ret(&mut s, nr::MMAP, [0, 4096, 3, anon, u64::MAX, 0]);
    assert!(mapped > 0, "a mapping, not an error: {mapped}");
    assert!(ret(&mut s, nr::BRK, [0, 0, 0, 0, 0, 0]) > 0);
    // A call on the device itself is still the device's: a read is the end, and none of the
    // devices is a terminal.
    let buf = mapped as u64;
    assert_eq!(ret(&mut s, nr::READ, [0, buf, 8, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::IOCTL, [0, 0x5401, buf, 0, 0, 0]), -25);
    assert!(s.memory().bytes(buf, 8).is_some());
}

#[test]
fn a_descriptor_is_an_int_so_at_fdcwd_with_zero_upper_bits_is_still_the_working_folder() {
    // A C library may load -100 into a 64-bit register with the upper 32 bits zero; the kernel
    // reads an `int`.
    const FDCWD32: u64 = 0xffff_ff9c;
    let mut rig = Rig::new();
    let dir = rig.cstr(b"/work");
    let file = rig.cstr(b"/work/f");
    let readme = rig.cstr(b"/README.md");
    let buf = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::MKDIRAT, [FDCWD32, dir, 0o755, 0, 0, 0]), 0);
    let fd = ret(&mut s, nr::OPENAT, [FDCWD32, file, 0o101, 0o644, 0, 0]);
    assert!(fd >= 3, "{fd}");
    // The same descriptor with garbage in the upper 32 bits.
    let high = (7u64 << 32) | fd as u64;
    assert_eq!(ret(&mut s, nr::WRITE, [high, buf, 4, 0, 0, 0]), 4);
    assert_eq!(ret(&mut s, nr::CLOSE, [high, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::STATX, [FDCWD32, readme, 0, 0xfff, buf, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::UNLINKAT, [FDCWD32, file, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::UNLINKAT, [FDCWD32, dir, 0x200, 0, 0, 0]), 0);
}

#[test]
fn the_kernel_side_copies_are_not_carried_so_a_copy_falls_back_to_read_and_write() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    for call in [nr::COPY_FILE_RANGE, nr::SENDFILE, nr::SPLICE] {
        assert_eq!(ret(&mut s, call, [3, 0, 4, 0, 1 << 30, 0]), -errno::ENOSYS);
    }
}

/// The mode `newfstatat` gives for `path`, or the error.
fn mode_of(
    s: &mut belljar_linux::Sentry<'_, belljar_linux::SliceMemory<'_>>,
    path: u64,
    buf: u64,
) -> Result<u32, i64> {
    match ret(s, nr::NEWFSTATAT, [AT_FDCWD, path, buf, 0, 0, 0]) {
        0 => Ok(u32::from_le_bytes(
            s.memory().bytes(buf + 16, 4).unwrap().try_into().unwrap(),
        )),
        e => Err(e),
    }
}

/// The `d_type` of each name `getdents64` lists in the folder `path`.
fn listed(
    s: &mut belljar_linux::Sentry<'_, belljar_linux::SliceMemory<'_>>,
    path: u64,
    buf: u64,
) -> Vec<(Vec<u8>, u8)> {
    let fd = ret(s, nr::OPENAT, [AT_FDCWD, path, 0o200000, 0, 0, 0]);
    assert!(fd >= 0, "{fd}");
    let n = ret(s, nr::GETDENTS64, [fd as u64, buf, 4096, 0, 0, 0]);
    assert!(n > 0, "{n}");
    let bytes = s.memory().bytes(buf, n as usize).unwrap().to_vec();
    assert_eq!(ret(s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    let mut out = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let len = u16::from_le_bytes([bytes[at + 16], bytes[at + 17]]) as usize;
        let name = &bytes[at + 19..at + len];
        let name = &name[..name.iter().position(|&b| b == 0).unwrap()];
        out.push((name.to_vec(), bytes[at + 18]));
        at += len;
    }
    out
}

#[test]
fn mknodat_makes_a_regular_file_a_fifo_and_a_socket_and_refuses_a_device() {
    // As Linux answers a process without CAP_MKNOD: `apk --initdb` makes `dev/null` and goes on
    // when it is refused.
    let mut rig = Rig::new();
    let (dir, file, null, fifo, sock, moved) = (
        rig.cstr(b"/made"),
        rig.cstr(b"/made/empty"),
        rig.cstr(b"/made/null"),
        rig.cstr(b"/made/fifo"),
        rig.cstr(b"/made/sock"),
        rig.cstr(b"/made/fifo2"),
    );
    let buf = rig.put(&[0; 4096]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, file, 0o100_640, 0, 0, 0]),
        0
    );
    assert_eq!(
        mode_of(&mut s, file, buf).map(|m| m & 0o170_777),
        Ok(0o100_640 & !0o022),
        "a regular file, the umask taken off"
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, file, 0o100_644, 0, 0, 0]),
        -errno::EEXIST
    );
    let char_dev = 0o020_666;
    let dev = (1 << 8) | 3;
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, null, char_dev, dev, 0, 0]),
        -errno::EPERM
    );
    assert_eq!(
        mode_of(&mut s, null, buf),
        Err(-errno::ENOENT),
        "a refused device leaves nothing"
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, null, 0o170_000, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, fifo, 0o010_644, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, sock, 0o140_755, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, fifo, 0o010_644, 0, 0, 0]),
        -errno::EEXIST
    );
    assert_eq!(mode_of(&mut s, fifo, buf), Ok(0o010_644));
    assert_eq!(mode_of(&mut s, sock, buf), Ok(0o140_755));
    let mut names = listed(&mut s, dir, buf);
    names.sort();
    assert_eq!(
        names,
        [
            (b".".to_vec(), 4),
            (b"..".to_vec(), 4),
            (b"empty".to_vec(), 8),
            (b"fifo".to_vec(), 1),
            (b"sock".to_vec(), 12),
        ]
    );
    // Opening a socket node is ENXIO, as on Linux; a FIFO waits for its other end, which the
    // sentry does not join, so the call goes to the host.
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, sock, O_RDONLY, 0, 0, 0]),
        -errno::ENXIO
    );
    match s.syscall(nr::OPENAT, [AT_FDCWD, fifo, O_RDONLY, 0, 0, 0]) {
        belljar_linux::Step::Forward { nr: call, .. } => assert_eq!(call, nr::OPENAT),
        other => panic!("a FIFO was opened as a file: {other:?}"),
    }
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, fifo, 0o200000, 0, 0, 0]),
        -errno::ENOTDIR
    );
    // A node is renamed, changes mode and is removed as a file is.
    assert_eq!(
        ret(
            &mut s,
            nr::RENAMEAT,
            [AT_FDCWD, fifo, AT_FDCWD, moved, 0, 0]
        ),
        0
    );
    assert_eq!(
        ret(&mut s, nr::FCHMODAT, [AT_FDCWD, moved, 0o600, 0, 0, 0]),
        0
    );
    assert_eq!(mode_of(&mut s, moved, buf), Ok(0o010_600));
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, moved, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, sock, 0, 0, 0, 0]), 0);
    assert_eq!(mode_of(&mut s, sock, buf), Err(-errno::ENOENT));
}

#[test]
fn a_node_of_the_image_is_stated_listed_and_opened_as_linux_opens_it() {
    let mut tree = carboy_testkit::FakeTree::new();
    tree.fifo(b"run/pipe").socket(b"run/sock");
    let mut rig = Rig::of(&mut tree);
    let (run, pipe, sock, made) = (
        rig.cstr(b"/run"),
        rig.cstr(b"/run/pipe"),
        rig.cstr(b"/run/sock"),
        rig.cstr(b"/made"),
    );
    let buf = rig.put(&[0; 4096]);
    let mut s = rig.sentry();
    // The layer has no change: the image's own paths answer.
    assert_eq!(
        mode_of(&mut s, pipe, buf).map(|m| m & 0o170_000),
        Ok(0o010_000)
    );
    assert_eq!(
        mode_of(&mut s, sock, buf).map(|m| m & 0o170_000),
        Ok(0o140_000)
    );
    let mut names = listed(&mut s, run, buf);
    names.sort();
    assert_eq!(
        names,
        [
            (b".".to_vec(), 4),
            (b"..".to_vec(), 4),
            (b"pipe".to_vec(), 1),
            (b"sock".to_vec(), 12),
        ]
    );
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, sock, O_RDONLY, 0, 0, 0]),
        -errno::ENXIO
    );
    match s.syscall(nr::OPENAT, [AT_FDCWD, pipe, O_RDONLY, 0, 0, 0]) {
        belljar_linux::Step::Forward { nr: call, .. } => assert_eq!(call, nr::OPENAT),
        other => panic!("a FIFO was opened as a file: {other:?}"),
    }
    // After a change, the layer's paths answer the same.
    assert_eq!(
        ret(&mut s, nr::MKDIRAT, [AT_FDCWD, made, 0o755, 0, 0, 0]),
        0
    );
    assert_eq!(
        mode_of(&mut s, pipe, buf).map(|m| m & 0o170_000),
        Ok(0o010_000)
    );
    assert_eq!(
        ret(&mut s, nr::OPENAT, [AT_FDCWD, sock, O_RDONLY, 0, 0, 0]),
        -errno::ENXIO
    );
    match s.syscall(nr::OPENAT, [AT_FDCWD, pipe, O_RDONLY, 0, 0, 0]) {
        belljar_linux::Step::Forward { nr: call, .. } => assert_eq!(call, nr::OPENAT),
        other => panic!("a FIFO was opened as a file: {other:?}"),
    }
}
