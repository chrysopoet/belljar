//! Regression tests for Linux aarch64 ABI and syscall conformance fixes.

mod rig;

use belljar_linux::{Memory, Regs, Step, errno, nr};
use rig::*;

const O_RDWR: u64 = 2;
const O_DIRECTORY: u64 = 0o40000;
const O_NOFOLLOW: u64 = 0o100000;
const O_DIRECT: u64 = 0o200000;
const AT_REMOVEDIR: u64 = 0x200;
const PROT_READ: u64 = 1;
const PROT_WRITE: u64 = 2;
const MAP_SHARED: u64 = 1;
const MAP_PRIVATE: u64 = 2;

#[test]
fn aarch64_open_flags_distinguish_directory_nofollow_and_direct() {
    let mut rig = Rig::new();
    let file = rig.cstr(b"/f");
    let link = rig.cstr(b"/l");
    let dir = rig.cstr(b"/d");
    let mut s = rig.sentry();

    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, file, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::SYMLINKAT, [file, AT_FDCWD, link, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]), 0);

    // O_DIRECT (0o200000 on aarch64) must NOT be treated as O_DIRECTORY (0o40000).
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, file, O_RDWR | O_DIRECT, 0, 0, 0],
    );
    assert!(fd >= 0, "O_DIRECT on regular file must succeed: {fd}");
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);

    // O_DIRECTORY (0o40000 on aarch64) rejects regular files and accepts directories.
    assert_eq!(
        ret(
            &mut s,
            nr::OPENAT,
            [AT_FDCWD, file, O_RDONLY | O_DIRECTORY, 0, 0, 0]
        ),
        -errno::ENOTDIR
    );
    let dfd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, dir, O_RDONLY | O_DIRECTORY, 0, 0, 0],
    );
    assert!(dfd >= 0, "O_DIRECTORY on dir must succeed: {dfd}");
    assert_eq!(ret(&mut s, nr::CLOSE, [dfd as u64, 0, 0, 0, 0, 0]), 0);

    // O_NOFOLLOW (0o100000 on aarch64) rejects symlinks with ELOOP.
    assert_eq!(
        ret(
            &mut s,
            nr::OPENAT,
            [AT_FDCWD, link, O_RDONLY | O_NOFOLLOW, 0, 0, 0]
        ),
        -errno::ELOOP
    );
}

#[test]
fn absolute_paths_ignore_invalid_or_non_directory_dirfd() {
    let mut rig = Rig::new();
    let abs_file = rig.cstr(b"/abs.txt");
    let abs_link = rig.cstr(b"/abs.lnk");
    let target = rig.cstr(b"/abs.txt");
    let stat_buf = rig.put(&[0u8; 128]);
    let mut s = rig.sentry();

    let bad_fd = 999u64;
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [bad_fd, abs_file, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 0, "absolute openat must ignore bad dirfd: {fd}");

    // Using the regular file fd as dirfd must still work for absolute paths.
    assert_eq!(
        ret(
            &mut s,
            nr::SYMLINKAT,
            [target, fd as u64, abs_link, 0, 0, 0]
        ),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::NEWFSTATAT,
            [bad_fd, abs_file, stat_buf, 0, 0, 0]
        ),
        0
    );
    assert_eq!(ret(&mut s, nr::UNLINKAT, [bad_fd, abs_link, 0, 0, 0, 0]), 0);
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [fd as u64, abs_file, 0, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn unlinkat_rejects_unknown_flags_and_dot_entries() {
    let mut rig = Rig::new();
    let dir = rig.cstr(b"/sub");
    let dot = rig.cstr(b"/sub/.");
    let dotdot = rig.cstr(b"/sub/..");
    let file = rig.cstr(b"/sub/a");
    let mut s = rig.sentry();

    assert_eq!(ret(&mut s, nr::MKDIRAT, [AT_FDCWD, dir, 0o755, 0, 0, 0]), 0);
    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, file, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);

    // Unknown flag bits must return EINVAL even if AT_REMOVEDIR is also set.
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, file, 9999, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(&mut s, nr::UNLINKAT, [AT_FDCWD, dot, AT_REMOVEDIR, 0, 0, 0]),
        -errno::EINVAL
    );
    assert_eq!(
        ret(
            &mut s,
            nr::UNLINKAT,
            [AT_FDCWD, dotdot, AT_REMOVEDIR, 0, 0, 0]
        ),
        -errno::ENOTEMPTY
    );
}

#[test]
fn dev_zero_mmap_and_readonly_map_shared_mprotect_eacces() {
    let mut rig = Rig::new();
    let zero = rig.cstr(b"/dev/zero");
    let mut s = rig.sentry();

    let ro = ret(&mut s, nr::OPENAT, [AT_FDCWD, zero, O_RDONLY, 0, 0, 0]);
    assert!(ro >= 0);
    // MAP_SHARED | PROT_WRITE on read-only /dev/zero fails with EACCES.
    assert_eq!(
        ret(
            &mut s,
            nr::MMAP,
            [0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, ro as u64, 0]
        ),
        -errno::EACCES
    );
    // MAP_SHARED | PROT_READ succeeds, and upgrading to PROT_WRITE via mprotect returns EACCES.
    let addr = ret(
        &mut s,
        nr::MMAP,
        [0, 4096, PROT_READ, MAP_SHARED, ro as u64, 0],
    );
    assert!(addr > 0, "MAP_SHARED PROT_READ /dev/zero failed: {addr}");
    assert_eq!(
        ret(
            &mut s,
            nr::MPROTECT,
            [addr as u64, 4096, PROT_READ | PROT_WRITE, 0, 0, 0]
        ),
        -errno::EACCES
    );
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr as u64, 4096, 0, 0, 0, 0]), 0);

    // MAP_PRIVATE | PROT_READ | PROT_WRITE on read-only /dev/zero succeeds and is zero-filled.
    let priv_addr = ret(
        &mut s,
        nr::MMAP,
        [0, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, ro as u64, 0],
    );
    assert!(priv_addr > 0);
    assert_eq!(s.memory().bytes(priv_addr as u64, 8), Some(&[0u8; 8][..]));
    assert_eq!(
        ret(&mut s, nr::MUNMAP, [priv_addr as u64, 4096, 0, 0, 0, 0]),
        0
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [ro as u64, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn unlinked_map_shared_file_does_not_fail_exit_group_or_munmap() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"/ipc");
    let data = rig.put(&[b'A'; 4096]);
    let mut s = rig.sentry();

    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o600, 0, 0],
    );
    assert!(fd >= 0);
    assert_eq!(
        ret(&mut s, nr::WRITE, [fd as u64, data, 4096, 0, 0, 0]),
        4096
    );
    let addr = ret(
        &mut s,
        nr::MMAP,
        [0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd as u64, 0],
    );
    assert!(addr > 0);
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, path, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);

    // EXIT_GROUP must not fail with -ENOENT when flushing an unlinked MAP_SHARED file.
    assert_eq!(
        s.syscall(nr::EXIT_GROUP, [0, 0, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [0, 0, 0, 0, 0, 0]
        }
    );
}

#[test]
fn truncate_preadv_pwritev2_and_unprivileged_host_calls() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"/t");
    let wbuf = rig.put(b"hello world");
    let rbuf = rig.put(&[0u8; 16]);
    let wiov = rig.put(&[wbuf.to_le_bytes(), 11u64.to_le_bytes()].concat());
    let riov = rig.put(&[rbuf.to_le_bytes(), 5u64.to_le_bytes()].concat());
    let mut s = rig.sentry();

    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 0);
    assert_eq!(
        ret(
            &mut s,
            nr::PWRITEV2,
            [fd as u64, wiov, 1, (-1i64) as u64, 0, 0]
        ),
        11
    );
    assert_eq!(
        ret(&mut s, nr::PWRITEV2, [fd as u64, wiov, 1, 0, 0, 0x10]),
        -errno::ENOTSUP
    );
    assert_eq!(ret(&mut s, nr::TRUNCATE, [path, 5, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::PREADV, [fd as u64, riov, 1, 0, 0, 0]), 5);
    assert_eq!(s.memory().bytes(rbuf, 5), Some(&b"hello"[..]));
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);

    // Unprivileged capability-gated calls return EPERM cleanly.
    assert_eq!(
        ret(&mut s, nr::SETHOSTNAME, [path, 2, 0, 0, 0, 0]),
        -errno::EPERM
    );
    assert_eq!(
        ret(&mut s, nr::SETDOMAINNAME, [path, 2, 0, 0, 0, 0]),
        -errno::EPERM
    );
    assert_eq!(ret(&mut s, nr::UNSHARE, [0, 0, 0, 0, 0, 0]), -errno::EPERM);
}

#[test]
fn non_page_aligned_munmap_forgets_entire_shared_page() {
    // Regression for Go cmd/link OutBuf: mmap(MAP_SHARED, len=100), munmap(addr, 100),
    // ftruncate to 4096, write non-zero bytes in [100..4096), then exit_group.
    // A stale tail entry in the shared-mapping table must not overwrite [100..4096) with zeros.
    let mut rig = Rig::new();
    let path = rig.cstr(b"/out");
    let first = rig.put(&[b'X'; 100]);
    let second = rig.put(&[b'Y'; 4096]);
    let readback = rig.put(&[0u8; 4096]);
    let mut s = rig.sentry();

    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o644, 0, 0],
    );
    assert!(fd >= 0);
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd as u64, 100, 0, 0, 0, 0]), 0);
    let addr1 = ret(
        &mut s,
        nr::MMAP,
        [0, 100, PROT_READ | PROT_WRITE, MAP_SHARED, fd as u64, 0],
    );
    assert!(addr1 > 0);
    s.memory_mut()
        .bytes_mut(addr1 as u64, 100)
        .unwrap()
        .fill(b'X');
    // Unmap with the non-page-aligned length 100 (Linux unmaps the whole 4096-byte page).
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr1 as u64, 100, 0, 0, 0, 0]), 0);

    // Grow file and write 'Y' across [100..4096) via a second mapping.
    assert_eq!(ret(&mut s, nr::FTRUNCATE, [fd as u64, 4096, 0, 0, 0, 0]), 0);
    let addr2 = ret(
        &mut s,
        nr::MMAP,
        [0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd as u64, 0],
    );
    assert!(addr2 > 0);
    assert_eq!(s.memory().bytes(addr2 as u64, 100), Some(&[b'X'; 100][..]));
    s.memory_mut()
        .bytes_mut(addr2 as u64 + 100, 3996)
        .unwrap()
        .fill(b'Y');
    assert_eq!(ret(&mut s, nr::MUNMAP, [addr2 as u64, 4096, 0, 0, 0, 0]), 0);

    // Exit flush must not overwrite [100..4096) with zeros from any stale tail entry.
    assert_eq!(
        s.syscall(nr::EXIT_GROUP, [0, 0, 0, 0, 0, 0]),
        Step::Forward {
            nr: nr::EXIT_GROUP,
            args: [0, 0, 0, 0, 0, 0]
        }
    );

    // Verify file contents in the layer still hold 100 'X' followed by 3996 'Y'.
    assert_eq!(
        ret(&mut s, nr::PREAD64, [fd as u64, readback, 4096, 0, 0, 0]),
        4096
    );
    let got = s.memory().bytes(readback, 4096).unwrap();
    assert_eq!(&got[..100], &[b'X'; 100][..]);
    assert_eq!(&got[100..], &[b'Y'; 3996][..]);
    let _ = (first, second);
}

#[test]
fn deliver_sigsegv_populates_siginfo_and_fault_address() {
    const SIGSEGV: u64 = 11;
    const SEGV_MAPERR: i32 = 1;
    const SEGV_ACCERR: i32 = 2;
    const SA_SIGINFO: u64 = 4;
    const HANDLER: u64 = PROGRAM_BASE + 0x400;
    const FAULT_PC: u64 = PROGRAM_BASE + 0x800;
    const SP: u64 = STACK.1 - 0x2000;

    let mut rig = Rig::new();
    let mut act = [0u8; 32];
    act[0..8].copy_from_slice(&HANDLER.to_le_bytes());
    act[8..16].copy_from_slice(&SA_SIGINFO.to_le_bytes());
    let act_addr = rig.put(&act);
    let mask_addr = rig.put(&(1u64 << (SIGSEGV - 1)).to_le_bytes());
    let mut s = rig.sentry();

    let mut regs = Regs {
        sp: SP,
        pc: FAULT_PC,
        pstate: 0,
        x: [0; 31],
    };
    regs.x[0] = 0x1234;
    // Default SIGSEGV action is not delivered to a handler.
    assert!(!s.deliver_sigsegv(&mut regs, 0x18, false));

    // Install a SIGSEGV handler and deliver a MAPERR fault at 0x18.
    assert_eq!(
        ret(&mut s, nr::RT_SIGACTION, [SIGSEGV, act_addr, 0, 8, 0, 0]),
        0
    );
    assert!(s.deliver_sigsegv(&mut regs, 0x18, false));
    assert_eq!(regs.pc, HANDLER);
    assert_eq!(regs.x[0], SIGSEGV);
    let info = regs.x[1];
    let uc = regs.x[2];
    assert_eq!(
        u32::from_le_bytes(s.memory().bytes(info, 4).unwrap().try_into().unwrap()),
        SIGSEGV as u32
    );
    assert_eq!(
        u32::from_le_bytes(s.memory().bytes(info + 8, 4).unwrap().try_into().unwrap()) as i32,
        SEGV_MAPERR
    );
    assert_eq!(
        u64::from_le_bytes(s.memory().bytes(info + 16, 8).unwrap().try_into().unwrap()),
        0x18
    );
    // ucontext.uc_mcontext.fault_address is at offset 176 (UC + 176 -> MCONTEXT).
    assert_eq!(
        u64::from_le_bytes(s.memory().bytes(uc + 176, 8).unwrap().try_into().unwrap()),
        0x18
    );

    // rt_sigreturn restores the interrupted registers and unblocks SIGSEGV.
    assert!(s.sigreturn(&mut regs));
    assert_eq!(regs.pc, FAULT_PC);
    assert_eq!(regs.x[0], 0x1234);

    // Permission fault sets SEGV_ACCERR.
    assert!(s.deliver_sigsegv(&mut regs, 0xdead_beef, true));
    assert_eq!(
        u32::from_le_bytes(
            s.memory()
                .bytes(regs.x[1] + 8, 4)
                .unwrap()
                .try_into()
                .unwrap()
        ) as i32,
        SEGV_ACCERR
    );
    assert_eq!(
        u64::from_le_bytes(
            s.memory()
                .bytes(regs.x[1] + 16, 8)
                .unwrap()
                .try_into()
                .unwrap()
        ),
        0xdead_beef
    );
    assert!(s.sigreturn(&mut regs));

    // Blocked SIGSEGV is not delivered to a handler.
    assert_eq!(
        ret(&mut s, nr::RT_SIGPROCMASK, [0, mask_addr, 0, 8, 0, 0]),
        0
    );
    assert!(!s.deliver_sigsegv(&mut regs, 0x0, false));
}

#[test]
fn sendmsg_and_recvmsg_on_unix_socketpair() {
    const AF_UNIX: u64 = 1;
    const SOCK_STREAM: u64 = 1;
    const MSG_PEEK: u64 = 0x2;
    const MSG_NOSIGNAL: u64 = 0x4000;
    const MSG_CMSG_CLOEXEC: u64 = 0x4000_0000;

    let mut rig = Rig::new();
    let fds_ptr = rig.put(&[0u8; 8]);
    let pipe_ptr = rig.put(&[0u8; 8]);
    let part1 = rig.put(b"hello ");
    let part2 = rig.put(b"vitest!");
    let r1 = rig.put(&[0u8; 6]);
    let r2 = rig.put(&[0u8; 16]);
    let send_iov = rig.put(
        &[
            part1.to_le_bytes(),
            6u64.to_le_bytes(),
            part2.to_le_bytes(),
            7u64.to_le_bytes(),
        ]
        .concat(),
    );
    let recv_iov = rig.put(
        &[
            r1.to_le_bytes(),
            6u64.to_le_bytes(),
            r2.to_le_bytes(),
            16u64.to_le_bytes(),
        ]
        .concat(),
    );
    let mut smsg = [0u8; 56];
    smsg[16..24].copy_from_slice(&send_iov.to_le_bytes());
    smsg[24..32].copy_from_slice(&2u64.to_le_bytes());
    let smsg_ptr = rig.put(&smsg);

    let mut rmsg = [0u8; 56];
    rmsg[16..24].copy_from_slice(&recv_iov.to_le_bytes());
    rmsg[24..32].copy_from_slice(&2u64.to_le_bytes());
    rmsg[40..48].copy_from_slice(&64u64.to_le_bytes());
    rmsg[48..52].copy_from_slice(&0xffffu32.to_le_bytes());
    let rmsg_ptr = rig.put(&rmsg);

    let mut cmsg_send = smsg;
    cmsg_send[40..48].copy_from_slice(&16u64.to_le_bytes());
    let cmsg_send_ptr = rig.put(&cmsg_send);

    let mut s = rig.sentry();
    assert_eq!(
        ret(
            &mut s,
            nr::SOCKETPAIR,
            [AF_UNIX, SOCK_STREAM, 0, fds_ptr, 0, 0]
        ),
        0
    );
    let fdb = s.memory().bytes(fds_ptr, 8).unwrap();
    let fd0 = i32::from_le_bytes(fdb[..4].try_into().unwrap()) as u64;
    let fd1 = i32::from_le_bytes(fdb[4..].try_into().unwrap()) as u64;

    // Ancillary control data on sendmsg is rejected cleanly with ENOTSUP.
    assert_eq!(
        ret(&mut s, nr::SENDMSG, [fd0, cmsg_send_ptr, 0, 0, 0, 0]),
        -errno::ENOTSUP
    );

    // Scatter-gather sendmsg writes all 13 bytes.
    assert_eq!(
        ret(&mut s, nr::SENDMSG, [fd0, smsg_ptr, MSG_NOSIGNAL, 0, 0, 0]),
        13
    );

    // MSG_PEEK reads without draining, and clears msg_controllen/msg_flags.
    assert_eq!(
        ret(
            &mut s,
            nr::RECVMSG,
            [fd1, rmsg_ptr, MSG_PEEK | MSG_CMSG_CLOEXEC, 0, 0, 0]
        ),
        13
    );
    assert_eq!(s.memory().bytes(r1, 6), Some(&b"hello "[..]));
    assert_eq!(s.memory().bytes(r2, 7), Some(&b"vitest!"[..]));
    let out_hdr = s.memory().bytes(rmsg_ptr, 56).unwrap();
    assert_eq!(u64::from_le_bytes(out_hdr[40..48].try_into().unwrap()), 0);
    assert_eq!(u32::from_le_bytes(out_hdr[48..52].try_into().unwrap()), 0);

    // Subsequent recvmsg without MSG_PEEK drains the same 13 bytes.
    s.memory_mut().bytes_mut(r1, 6).unwrap().fill(0);
    s.memory_mut().bytes_mut(r2, 7).unwrap().fill(0);
    assert_eq!(
        ret(
            &mut s,
            nr::RECVMSG,
            [fd1, rmsg_ptr, MSG_CMSG_CLOEXEC, 0, 0, 0]
        ),
        13
    );
    assert_eq!(s.memory().bytes(r1, 6), Some(&b"hello "[..]));
    assert_eq!(s.memory().bytes(r2, 7), Some(&b"vitest!"[..]));

    // Non-socket fd returns ENOTSOCK.
    assert_eq!(ret(&mut s, nr::PIPE2, [pipe_ptr, 0, 0, 0, 0, 0]), 0);
    let pfd = i32::from_le_bytes(s.memory().bytes(pipe_ptr, 4).unwrap().try_into().unwrap()) as u64;
    assert_eq!(
        ret(&mut s, nr::RECVMSG, [pfd, rmsg_ptr, 0, 0, 0, 0]),
        -errno::ENOTSOCK
    );
    assert_eq!(
        ret(&mut s, nr::SENDMSG, [pfd, smsg_ptr, 0, 0, 0, 0]),
        -errno::ENOTSOCK
    );
}

#[test]
fn unlinked_open_file_supports_io_fstat_and_cleans_up_on_close() {
    let mut rig = Rig::new();
    let path = rig.cstr(b"/scratch");
    let data = rig.put(b"temp-capture");
    let rbuf = rig.put(&[0u8; 32]);
    let st = rig.put(&[0u8; 128]);
    let mut s = rig.sentry();

    let fd = ret(
        &mut s,
        nr::OPENAT,
        [AT_FDCWD, path, O_RDWR | O_CREAT, 0o600, 0, 0],
    );
    assert!(fd >= 0);
    // Unlink while open (Python tempfile.TemporaryFile / pytest capfd pattern).
    assert_eq!(ret(&mut s, nr::UNLINKAT, [AT_FDCWD, path, 0, 0, 0, 0]), 0);
    // Original path is gone.
    assert_eq!(
        ret(&mut s, nr::NEWFSTATAT, [AT_FDCWD, path, st, 0, 0, 0]),
        -errno::ENOENT
    );
    // Open fd still supports write, fstat (st_nlink == 0, st_size == 12), lseek, and read.
    assert_eq!(ret(&mut s, nr::WRITE, [fd as u64, data, 12, 0, 0, 0]), 12);
    assert_eq!(ret(&mut s, nr::FSTAT, [fd as u64, st, 0, 0, 0, 0]), 0);
    let stat_bytes = s.memory().bytes(st, 128).unwrap();
    assert_eq!(
        u32::from_le_bytes(stat_bytes[20..24].try_into().unwrap()),
        0,
        "unlinked file st_nlink must be 0"
    );
    assert_eq!(
        u64::from_le_bytes(stat_bytes[48..56].try_into().unwrap()),
        12,
        "unlinked file st_size must be 12"
    );
    assert_eq!(ret(&mut s, nr::LSEEK, [fd as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::READ, [fd as u64, rbuf, 12, 0, 0, 0]), 12);
    assert_eq!(s.memory().bytes(rbuf, 12), Some(&b"temp-capture"[..]));
    assert_eq!(ret(&mut s, nr::CLOSE, [fd as u64, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn loopback_tcp_ipv4_bind_listen_connect_accept_exchange() {
    const AF_INET: u64 = 2;
    const SOCK_STREAM: u64 = 1;
    const SOL_SOCKET: u64 = 1;
    const SO_DOMAIN: u64 = 39;
    const SO_ACCEPTCONN: u64 = 30;
    const IPPROTO_TCP: u64 = 6;
    const TCP_NODELAY: u64 = 1;
    const EADDRINUSE: i64 = 98;
    const ECONNREFUSED: i64 = 111;

    let mut rig = Rig::new();
    let mut bind_in = [0u8; 16];
    bind_in[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
    bind_in[4..8].copy_from_slice(&[127, 0, 0, 1]);
    let bind_ptr = rig.put(&bind_in);
    let mut ext_in = [0u8; 16];
    ext_in[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
    ext_in[2..4].copy_from_slice(&80u16.to_be_bytes());
    ext_in[4..8].copy_from_slice(&[1, 1, 1, 1]);
    let ext_ptr = rig.put(&ext_in);
    let name_out = rig.put(&[0u8; 16]);
    let peer_out = rig.put(&[0u8; 16]);
    let len_ptr = rig.put(&16u32.to_le_bytes());
    let opt_in = rig.put(&1u32.to_le_bytes());
    let opt_out = rig.put(&0u32.to_le_bytes());
    let opt_len = rig.put(&4u32.to_le_bytes());
    let msg = rig.put(b"ping-v4");
    let rbuf = rig.put(&[0u8; 16]);
    let mut s = rig.sentry();

    let srv = ret(&mut s, nr::SOCKET, [AF_INET, SOCK_STREAM, 0, 0, 0, 0]);
    assert!(srv >= 0);
    assert_eq!(
        ret(&mut s, nr::BIND, [srv as u64, bind_ptr, 16, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKNAME,
            [srv as u64, name_out, len_ptr, 0, 0, 0]
        ),
        0
    );
    let bound_bytes = s.memory().bytes(name_out, 16).unwrap().to_vec();
    let port = u16::from_be_bytes([bound_bytes[2], bound_bytes[3]]);
    assert!(port >= 49_152, "expected ephemeral port, got {port}");
    assert_eq!(ret(&mut s, nr::LISTEN, [srv as u64, 8, 0, 0, 0, 0]), 0);

    // SO_ACCEPTCONN reports 1 on listener.
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKOPT,
            [srv as u64, SOL_SOCKET, SO_ACCEPTCONN, opt_out, opt_len, 0]
        ),
        0
    );
    assert_eq!(
        u32::from_le_bytes(s.memory().bytes(opt_out, 4).unwrap().try_into().unwrap()),
        1
    );

    // Duplicate bind on same IP+port returns EADDRINUSE.
    let dup = ret(&mut s, nr::SOCKET, [AF_INET, SOCK_STREAM, 0, 0, 0, 0]);
    assert!(dup >= 0);
    assert_eq!(
        ret(&mut s, nr::BIND, [dup as u64, name_out, 16, 0, 0, 0]),
        -EADDRINUSE
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [dup as u64, 0, 0, 0, 0, 0]), 0);

    // Connect to unbound loopback port returns ECONNREFUSED; non-loopback returns EACCES.
    let probe = ret(&mut s, nr::SOCKET, [AF_INET, SOCK_STREAM, 0, 0, 0, 0]);
    assert_eq!(
        ret(&mut s, nr::CONNECT, [probe as u64, bind_ptr, 16, 0, 0, 0]),
        -ECONNREFUSED
    );
    assert_eq!(
        ret(&mut s, nr::CONNECT, [probe as u64, ext_ptr, 16, 0, 0, 0]),
        -errno::EACCES
    );
    assert_eq!(ret(&mut s, nr::CLOSE, [probe as u64, 0, 0, 0, 0, 0]), 0);

    // Client connects to bound port, server accepts, exchanges bytes, sets TCP_NODELAY.
    let cli = ret(
        &mut s,
        nr::SOCKET,
        [AF_INET, SOCK_STREAM, IPPROTO_TCP, 0, 0, 0],
    );
    assert!(cli >= 0);
    assert_eq!(
        ret(&mut s, nr::CONNECT, [cli as u64, name_out, 16, 0, 0, 0]),
        0
    );
    s.memory_mut()
        .bytes_mut(len_ptr, 4)
        .unwrap()
        .copy_from_slice(&16u32.to_le_bytes());
    let acc = ret(
        &mut s,
        nr::ACCEPT4,
        [srv as u64, peer_out, len_ptr, 0, 0, 0],
    );
    assert!(acc >= 0);
    let peer = s.memory().bytes(peer_out, 16).unwrap();
    assert_eq!(&peer[0..2], &(AF_INET as u16).to_le_bytes());
    assert_eq!(&peer[4..8], &[127, 0, 0, 1]);
    assert_ne!(u16::from_be_bytes([peer[2], peer[3]]), 0);

    assert_eq!(
        ret(
            &mut s,
            nr::SETSOCKOPT,
            [acc as u64, IPPROTO_TCP, TCP_NODELAY, opt_in, 4, 0]
        ),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKOPT,
            [acc as u64, SOL_SOCKET, SO_DOMAIN, opt_out, opt_len, 0]
        ),
        0
    );
    assert_eq!(
        u32::from_le_bytes(s.memory().bytes(opt_out, 4).unwrap().try_into().unwrap()),
        AF_INET as u32
    );

    assert_eq!(ret(&mut s, nr::WRITE, [cli as u64, msg, 7, 0, 0, 0]), 7);
    assert_eq!(ret(&mut s, nr::READ, [acc as u64, rbuf, 16, 0, 0, 0]), 7);
    assert_eq!(s.memory().bytes(rbuf, 7), Some(&b"ping-v4"[..]));

    assert_eq!(ret(&mut s, nr::CLOSE, [cli as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [acc as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [srv as u64, 0, 0, 0, 0, 0]), 0);
}

#[test]
fn loopback_tcp_ipv6_bind_listen_connect_accept_exchange() {
    const AF_INET6: u64 = 10;
    const SOCK_STREAM: u64 = 1;
    const IPPROTO_IPV6: u64 = 41;
    const IPV6_V6ONLY: u64 = 26;

    let mut rig = Rig::new();
    let mut bind_in6 = [0u8; 28];
    bind_in6[0..2].copy_from_slice(&(AF_INET6 as u16).to_le_bytes());
    bind_in6[23] = 1; // ::1
    let bind_ptr = rig.put(&bind_in6);
    let name_out = rig.put(&[0u8; 28]);
    let peer_out = rig.put(&[0u8; 28]);
    let len_ptr = rig.put(&28u32.to_le_bytes());
    let opt_one = rig.put(&1u32.to_le_bytes());
    let msg = rig.put(b"hello-v6");
    let rbuf = rig.put(&[0u8; 16]);
    let mut s = rig.sentry();

    let srv = ret(&mut s, nr::SOCKET, [AF_INET6, SOCK_STREAM, 0, 0, 0, 0]);
    assert!(srv >= 0);
    assert_eq!(
        ret(
            &mut s,
            nr::SETSOCKOPT,
            [srv as u64, IPPROTO_IPV6, IPV6_V6ONLY, opt_one, 4, 0]
        ),
        0
    );
    assert_eq!(
        ret(&mut s, nr::BIND, [srv as u64, bind_ptr, 28, 0, 0, 0]),
        0
    );
    assert_eq!(
        ret(
            &mut s,
            nr::GETSOCKNAME,
            [srv as u64, name_out, len_ptr, 0, 0, 0]
        ),
        0
    );
    let bound = s.memory().bytes(name_out, 28).unwrap();
    assert_eq!(&bound[0..2], &(AF_INET6 as u16).to_le_bytes());
    assert_ne!(u16::from_be_bytes([bound[2], bound[3]]), 0);
    assert_eq!(ret(&mut s, nr::LISTEN, [srv as u64, 4, 0, 0, 0, 0]), 0);

    let cli = ret(&mut s, nr::SOCKET, [AF_INET6, SOCK_STREAM, 0, 0, 0, 0]);
    assert!(cli >= 0);
    assert_eq!(
        ret(&mut s, nr::CONNECT, [cli as u64, name_out, 28, 0, 0, 0]),
        0
    );
    s.memory_mut()
        .bytes_mut(len_ptr, 4)
        .unwrap()
        .copy_from_slice(&28u32.to_le_bytes());
    let acc = ret(
        &mut s,
        nr::ACCEPT4,
        [srv as u64, peer_out, len_ptr, 0, 0, 0],
    );
    assert!(acc >= 0);
    let peer = s.memory().bytes(peer_out, 28).unwrap();
    assert_eq!(&peer[0..2], &(AF_INET6 as u16).to_le_bytes());
    assert_eq!(peer[23], 1);

    assert_eq!(ret(&mut s, nr::WRITE, [acc as u64, msg, 8, 0, 0, 0]), 8);
    assert_eq!(ret(&mut s, nr::READ, [cli as u64, rbuf, 16, 0, 0, 0]), 8);
    assert_eq!(s.memory().bytes(rbuf, 8), Some(&b"hello-v6"[..]));

    assert_eq!(ret(&mut s, nr::CLOSE, [cli as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [acc as u64, 0, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::CLOSE, [srv as u64, 0, 0, 0, 0, 0]), 0);
}
