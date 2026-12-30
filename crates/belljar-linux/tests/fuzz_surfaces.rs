//! Deterministic seeded fuzzing of `belljar-linux`'s untrusted guest-facing surfaces:
//! syscall decoding (including writable-layer calls, process/thread/signal/memory/IPC calls, and
//! arbitrary unknown syscall numbers) and ELF/script loading (`elf::read`, `elf::place`,
//! `elf::write_stack`, `elf::interpreter_path`, `script`).

use std::sync::atomic::AtomicU64;

use belljar_image::layer::{Capacity, Layer, LayerLayout};
use belljar_image::{DEFAULT_MISSES, Image, ReadSet};
use belljar_linux::elf::{self, Aux, PAGE};
use belljar_linux::{
    Clock, Heap, LayerZone, MAX_PROCS, PIPE_SIZE, PIPES, Processes, Sentry, SliceMemory, Step, nr,
    script,
};
use belljar_testkit::image::{Cases, FakeTree};

const PROGRAM_BASE: u64 = 0x4020_0000;
const BRK_LIMIT: u64 = 0x40A0_0000;
const WINDOW: (u64, u64) = (0x40A0_0000, 0x40C0_0000);
const STACK: (u64, u64) = (0x40E0_0000, 0x4120_0000);
const IMAGE_BASE: u64 = 0x8000_0000;

fn synthetic_elf(kind: u16, vaddr: u64, body: &[u8], bss: u64, interp: Option<&[u8]>) -> Vec<u8> {
    let mut f = vec![0u8; 0x1000 + body.len()];
    f[0..4].copy_from_slice(b"\x7fELF");
    f[4] = 2;
    f[5] = 1;
    f[16..18].copy_from_slice(&kind.to_le_bytes());
    f[18..20].copy_from_slice(&183u16.to_le_bytes());
    f[24..32].copy_from_slice(&vaddr.to_le_bytes());
    f[32..40].copy_from_slice(&64u64.to_le_bytes());
    f[54..56].copy_from_slice(&56u16.to_le_bytes());
    let n: u16 = if interp.is_some() { 2 } else { 1 };
    f[56..58].copy_from_slice(&n.to_le_bytes());
    let ph = 64;
    f[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
    f[ph + 4..ph + 8].copy_from_slice(&5u32.to_le_bytes()); // PF_R | PF_X
    f[ph + 8..ph + 16].copy_from_slice(&0x1000u64.to_le_bytes());
    f[ph + 16..ph + 24].copy_from_slice(&vaddr.to_le_bytes());
    f[ph + 32..ph + 40].copy_from_slice(&(body.len() as u64).to_le_bytes());
    f[ph + 40..ph + 48].copy_from_slice(&(body.len() as u64 + bss).to_le_bytes());
    if let Some(path) = interp {
        let ph = 120;
        f[ph..ph + 4].copy_from_slice(&3u32.to_le_bytes());
        f[ph + 4..ph + 8].copy_from_slice(&4u32.to_le_bytes());
        f[ph + 8..ph + 16].copy_from_slice(&0x200u64.to_le_bytes());
        f[ph + 32..ph + 40].copy_from_slice(&(path.len() as u64 + 1).to_le_bytes());
        f[0x200..0x200 + path.len()].copy_from_slice(path);
    }
    f[0x1000..].copy_from_slice(body);
    f
}

fn mutate_bytes(cases: &mut Cases, seed_bytes: &[u8]) -> Vec<u8> {
    let mut out = seed_bytes.to_vec();
    if out.is_empty() {
        return out;
    }
    let edits = (cases.below(12) + 1) as usize;
    for _ in 0..edits {
        match cases.below(4) {
            0 => {
                let at = cases.below(out.len() as u64) as usize;
                out[at] ^= 1u8 << (cases.below(8) as u32);
            }
            1 => {
                let at = cases.below(out.len() as u64) as usize;
                out[at] = cases.below(256) as u8;
            }
            2 if out.len() >= 8 => {
                let at = cases.below((out.len() - 7) as u64) as usize;
                let special: [u64; 6] = [0, 1, 56, PAGE, u64::MAX - 7, u64::MAX];
                let val = special[cases.below(special.len() as u64) as usize];
                out[at..at + 8].copy_from_slice(&val.to_le_bytes());
            }
            _ => {
                let new_len = cases.below(out.len() as u64 + 1) as usize;
                out.truncate(new_len);
                if out.is_empty() {
                    break;
                }
            }
        }
    }
    out
}

fn fuzz_elf_surface(cases: &mut Cases) {
    let valid_exec = synthetic_elf(2, PROGRAM_BASE, &[0x1f, 0x20, 0x03, 0xd5], 0x2000, None);
    let valid_pie = synthetic_elf(
        3,
        0,
        &[0x1f, 0x20, 0x03, 0xd5],
        0x1000,
        Some(b"/lib/ld-linux-aarch64.so.1"),
    );
    let valid_interp = synthetic_elf(3, 0, &[0x1f, 0x20, 0x03, 0xd5], 0x1000, None);
    let parsed_interp = elf::read(&valid_interp, valid_interp.len() as u64).expect("valid interp");
    let mem = (PROGRAM_BASE, 0x4400_0000);
    let low = (0x10000, 0x4010_0000);

    for i in 0..1_500 {
        let bytes = match i % 5 {
            0 => mutate_bytes(cases, &valid_exec),
            1 => mutate_bytes(cases, &valid_pie),
            2 => mutate_bytes(cases, &valid_interp),
            3 => {
                let len = cases.below(512) as usize;
                (0..len).map(|_| cases.below(256) as u8).collect()
            }
            _ => {
                let mut v = b"#!".to_vec();
                let len = cases.below(320) as usize;
                for _ in 0..len {
                    let b = match cases.below(8) {
                        0 => b' ',
                        1 => b'\t',
                        2 => b'\n',
                        3 => 0,
                        _ => (cases.below(95) as u8) + 32,
                    };
                    v.push(b);
                }
                v
            }
        };

        let _ = script(&bytes);
        let _ = elf::interpreter_path(&bytes);
        let file_lens = [
            bytes.len() as u64,
            cases.below(bytes.len() as u64 + 1),
            (bytes.len() as u64).saturating_add(cases.below(1 << 20)),
            u64::MAX,
        ];
        for file_len in file_lens {
            if let Ok(parsed) = elf::read(&bytes, file_len) {
                let _ = parsed.interpreter(&bytes);
                let _ = parsed.interpreter_at();
                let _ = elf::range_for(&parsed, &[mem, low]);
                let _ = elf::range_for(&parsed, &[(0, 0), mem]);
                if let Ok(placed) = elf::place(&parsed, None, mem) {
                    let arg0: &[u8] = b"/bin/fuzz";
                    let arg1: &[u8] = &bytes[..bytes.len().min(64)];
                    let args = [arg0, arg1];
                    let env: [&[u8]; 1] = [b"K=V"];
                    let need = elf::stack_len(args.into_iter(), env.into_iter(), arg0);
                    let mut stack = vec![0u8; need];
                    let res = elf::write_stack(
                        &mut stack,
                        0x4400_0000,
                        args.into_iter(),
                        env.into_iter(),
                        arg0,
                        &placed.aux,
                        [0xaa; 16],
                    );
                    assert!(res.is_ok(), "sized stack must succeed");
                }
                let _ = elf::place(&parsed, Some(&parsed_interp), mem);
                let _ = elf::place(&parsed, Some(&parsed), mem);
            }
        }
    }

    // Degenerate write_stack calls: tiny buffers, low top addresses, empty args/env.
    for len in [0usize, 1, 7, 16, 128, 512] {
        let mut buf = vec![0u8; len];
        let _ = elf::write_stack(
            &mut buf,
            len as u64,
            core::iter::empty::<&[u8]>(),
            core::iter::empty::<&[u8]>(),
            b"",
            &Aux::default(),
            [0; 16],
        );
    }
}

fn fuzz_syscall_surface_with_layer(seed: u64) {
    let mut cases = Cases::new(seed);
    let mut tree = FakeTree::new();
    tree.folder(b"dir");
    tree.file(b"dir/file.txt", b"initial content\n");
    tree.file(b"top.txt", b"hello\n");
    tree.symlink(b"link", b"top.txt");
    let prog_elf = synthetic_elf(3, 0, &[0x1f, 0x20, 0x03, 0xd5], 0x1000, None);
    tree.file(b"prog", &prog_elf);
    tree.file(b"script", b"#!/prog arg\n");
    let image_bytes = belljar_testkit::image::image_of(&tree, 1);
    let image = Image::open(&image_bytes).expect("valid image");

    let cap = Capacity {
        entries: 128,
        path_bytes: 1 << 13,
        extents: 128,
        data_pages: 128,
    };
    let total = LayerLayout::new(cap).expect("layout").total as usize;
    let mut layer_mem = vec![0u8; total];
    Layer::new(&mut layer_mem, &image, cap, 64).expect("layer");
    let mut paths = vec![0u8; LayerZone::PATHS_LEN];

    let bits: Vec<AtomicU64> = (0..ReadSet::words_for(image.number_space()).max(1))
        .map(|_| AtomicU64::new(0))
        .collect();
    let misses: Vec<AtomicU64> = (0..DEFAULT_MISSES).map(|_| AtomicU64::new(0)).collect();
    let mut table = Box::new(Processes::NEW);
    let mut program = vec![0u8; 1 << 16];
    for b in &mut program {
        *b = cases.below(256) as u8;
    }
    // Seed a handful of real NUL-terminated paths inside program memory so deep paths execute.
    let seeded_paths: [&[u8]; 8] = [
        b"/top.txt\0",
        b"/dir/file.txt\0",
        b"/dir/new\0",
        b"/dir/renamed\0",
        b"/link\0",
        b"/proc/stat\0",
        b"/dev/null\0",
        b"/prog\0",
    ];
    for (idx, p) in seeded_paths.iter().enumerate() {
        let off = idx * 32;
        program[off..off + p.len()].copy_from_slice(p);
    }

    let mut pipes = vec![0u8; PIPES * PIPE_SIZE];
    let mut watches = vec![0u8; belljar_linux::inotify::INOTIFY_AREA];
    let mut heaps: Vec<Heap> = (0..MAX_PROCS).map(|_| Heap::EMPTY).collect();
    let heap = Heap::split(0x4040_0000, BRK_LIMIT, WINDOW.0, WINDOW.1)
        .and_then(|h| h.with_floor(PROGRAM_BASE))
        .and_then(|h| h.with_stack(STACK.0, STACK.1))
        .expect("layout");

    let mut sentry = Sentry::new(
        image,
        SliceMemory::new(PROGRAM_BASE, &mut program, IMAGE_BASE, &image_bytes)
            .with_pipes(&mut pipes)
            .with_watch_area(&mut watches)
            .with_records(&mut heaps),
        ReadSet::new(&bits, &misses),
        &mut table,
    )
    .with_clock(Clock {
        epoch_ns: 1_700_000_000_000_000_000,
        start: 0,
        frequency: 24_000_000,
    })
    .with_heap(heap)
    .with_layer(LayerZone {
        mem: &mut layer_mem,
        budget: 64,
        paths: &mut paths,
    });

    let calls = [
        nr::OPENAT,
        nr::OPENAT2,
        nr::CLOSE,
        nr::CLOSE_RANGE,
        nr::READ,
        nr::PREAD64,
        nr::READV,
        nr::PREADV2,
        nr::WRITE,
        nr::PWRITE64,
        nr::WRITEV,
        nr::PWRITEV,
        nr::LSEEK,
        nr::GETDENTS64,
        nr::FSTAT,
        nr::NEWFSTATAT,
        nr::STATX,
        nr::STATFS,
        nr::FSTATFS,
        nr::READLINKAT,
        nr::FACCESSAT,
        nr::FACCESSAT2,
        nr::MKDIRAT,
        nr::MKNODAT,
        nr::UNLINKAT,
        nr::SYMLINKAT,
        nr::LINKAT,
        nr::RENAMEAT,
        nr::RENAMEAT2,
        nr::FTRUNCATE,
        nr::FALLOCATE,
        nr::FCHMOD,
        nr::FCHMODAT,
        nr::FCHMODAT2,
        nr::FCHOWN,
        nr::FCHOWNAT,
        nr::UTIMENSAT,
        nr::FSYNC,
        nr::FDATASYNC,
        nr::GETCWD,
        nr::CHDIR,
        nr::FCHDIR,
        nr::UMASK,
        nr::BRK,
        nr::MMAP,
        nr::MUNMAP,
        nr::MREMAP,
        nr::MPROTECT,
        nr::MINCORE,
        nr::MADVISE,
        nr::MSYNC,
        nr::DUP,
        nr::DUP3,
        nr::PIPE2,
        nr::FCNTL,
        nr::IOCTL,
        nr::FLOCK,
        nr::EVENTFD2,
        nr::EPOLL_CREATE1,
        nr::EPOLL_CTL,
        nr::EPOLL_PWAIT,
        nr::EPOLL_PWAIT2,
        nr::PPOLL,
        nr::PSELECT6,
        nr::INOTIFY_INIT1,
        nr::INOTIFY_ADD_WATCH,
        nr::INOTIFY_RM_WATCH,
        nr::SOCKETPAIR,
        nr::SENDTO,
        nr::RECVFROM,
        nr::GETSOCKNAME,
        nr::GETSOCKOPT,
        nr::SHUTDOWN,
        nr::FUTEX,
        nr::NANOSLEEP,
        nr::CLOCK_NANOSLEEP,
        nr::GETITIMER,
        nr::SETITIMER,
        nr::TIMER_CREATE,
        nr::TIMER_GETTIME,
        nr::TIMER_SETTIME,
        nr::TIMER_DELETE,
        nr::RT_SIGACTION,
        nr::RT_SIGPROCMASK,
        nr::RT_SIGPENDING,
        nr::RT_SIGTIMEDWAIT,
        nr::RT_SIGSUSPEND,
        nr::RT_SIGRETURN,
        nr::SIGALTSTACK,
        nr::KILL,
        nr::TKILL,
        nr::TGKILL,
        nr::CLONE,
        nr::CLONE3,
        nr::WAIT4,
        nr::WAITID,
        nr::EXECVE,
        nr::EXECVEAT,
        nr::SET_TID_ADDRESS,
        nr::SET_ROBUST_LIST,
        nr::SCHED_SETAFFINITY,
        nr::SCHED_GETAFFINITY,
        nr::SCHED_GETSCHEDULER,
        nr::SCHED_GETPARAM,
        nr::SCHED_YIELD,
        nr::SETPGID,
        nr::GETPGID,
        nr::GETSID,
        nr::SETSID,
        nr::GETRESUID,
        nr::GETRESGID,
        nr::GETGROUPS,
        nr::PRLIMIT64,
        nr::SYSINFO,
        nr::CAPGET,
        nr::MOUNT,
        nr::UMOUNT2,
        nr::IO_URING_SETUP,
        nr::IO_URING_ENTER,
        nr::IO_URING_REGISTER,
        nr::PIDFD_OPEN,
        nr::PIDFD_SEND_SIGNAL,
        nr::LANDLOCK_CREATE_RULESET,
        nr::COPY_FILE_RANGE,
        nr::SENDFILE,
        nr::SPLICE,
        nr::TEE,
        nr::RSEQ,
        nr::PRCTL,
        nr::GETRUSAGE,
    ];

    for step_idx in 0..1_500u64 {
        sentry.at(1_000_000 + step_idx * 1_000);
        sentry.on_thread(cases.below(4) as u32);
        let call = match cases.below(10) {
            0 => cases.below(512),
            1 => cases.number(),
            _ => calls[cases.below(calls.len() as u64) as usize],
        };
        let mut args = [0u64; 6];
        for arg in &mut args {
            *arg = match cases.below(7) {
                0 => PROGRAM_BASE + (cases.below(seeded_paths.len() as u64) * 32),
                1 => PROGRAM_BASE + cases.below(1 << 16),
                2 => cases.below(64),
                3 => (-100i64) as u64,
                4 => u64::MAX - cases.below(16),
                5 => WINDOW.0 + cases.below(0x20_0000),
                _ => cases.number(),
            };
        }
        match sentry.syscall(call, args) {
            Step::Return(v) => {
                assert!(
                    v >= 0 || (-v) <= 133,
                    "seed {seed} call {call}: invalid errno {v}"
                );
            }
            Step::Forward { .. }
            | Step::Spill { .. }
            | Step::Start(_)
            | Step::Block(_)
            | Step::Wait(_)
            | Step::Wake(_)
            | Step::Sleep(_)
            | Step::ExitThread(_)
            | Step::ExitProcess(_)
            | Step::Stop(_)
            | Step::Exec(_)
            | Step::ExecFailed
            | Step::BlockLinks { .. } => {}
        }
    }
}

#[test]
fn syscall_decoding_and_elf_loading_never_panic_on_untrusted_input() {
    let mut cases = Cases::new(0x5eed_cafe);
    fuzz_elf_surface(&mut cases);
    for seed in 0..16u64 {
        fuzz_syscall_surface_with_layer(0x1000 + seed);
    }
}
