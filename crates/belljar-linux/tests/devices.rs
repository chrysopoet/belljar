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

#[test]
fn mknodat_makes_a_regular_file_refuses_a_device_and_leaves_a_fifo_to_the_host() {
    // As Linux answers a process without CAP_MKNOD: `apk --initdb` makes `dev/null` and goes on
    // when it is refused.
    let mut rig = Rig::new();
    let (dir, file, null, fifo) = (
        rig.cstr(b"/made"),
        rig.cstr(b"/made/empty"),
        rig.cstr(b"/made/null"),
        rig.cstr(b"/made/fifo"),
    );
    let buf = rig.put(&[0; 256]);
    let mut s = rig.sentry();
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, file, 0o100_640, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, file, buf, 0, 0, 0]),
        0
    );
    let mode = u32::from_le_bytes(s.memory().bytes(buf + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(
        mode & 0o170_777,
        0o100_640 & !0o022,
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
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, null, buf, 0, 0, 0]),
        -errno::ENOENT,
        "a refused device leaves nothing"
    );
    assert_eq!(
        ret(&mut s, nr::MKNODAT, [AT_FDCWD, null, 0o170_000, 0, 0, 0]),
        -errno::EINVAL
    );
    match s.syscall(nr::MKNODAT, [AT_FDCWD, fifo, 0o010_644, 0, 0, 0]) {
        belljar_linux::Step::Forward { nr: call, .. } => assert_eq!(call, nr::MKNODAT),
        other => panic!("a FIFO was answered: {other:?}"),
    }
}
