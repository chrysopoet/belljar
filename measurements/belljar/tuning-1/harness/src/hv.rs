//! Hypervisor.framework and the Mach calls the probes use, through their own declarations, and the run loop.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use belljar_spike_1::{
    BASE, Error, SENTRY_BASE, SENTRY_STACK, SIZE, TABLES, USER_STACK, build_tables, load_elf,
    load_sentry, start_offset,
};

#[repr(C)]
pub struct ExitInfo {
    reason: u32,
    syndrome: u64,
    virtual_address: u64,
    physical_address: u64,
}

#[link(name = "Hypervisor", kind = "framework")]
unsafe extern "C" {
    fn hv_vm_create(config: *mut c_void) -> i32;
    fn hv_vm_destroy() -> i32;
    fn hv_vm_unmap(ipa: u64, size: usize) -> i32;
    fn hv_vm_map(addr: *mut c_void, ipa: u64, size: usize, flags: u64) -> i32;
    fn hv_vcpu_create(vcpu: *mut u64, exit: *mut *const ExitInfo, config: *mut c_void) -> i32;
    fn hv_vcpu_destroy(vcpu: u64) -> i32;
    fn hv_vcpu_run(vcpu: u64) -> i32;
    fn hv_vcpu_get_reg(vcpu: u64, reg: u32, value: *mut u64) -> i32;
    fn hv_vcpu_set_reg(vcpu: u64, reg: u32, value: u64) -> i32;
    fn hv_vcpu_set_sys_reg(vcpu: u64, reg: u16, value: u64) -> i32;
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn mlock(addr: *const c_void, len: usize) -> i32;
    fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    fn task_info(task: u32, flavor: i32, info: *mut i32, count: *mut u32) -> i32;
    fn mach_vm_remap(
        target: u32,
        address: *mut u64,
        size: u64,
        mask: u64,
        flags: i32,
        src_task: u32,
        src_address: u64,
        copy: i32,
        cur: *mut i32,
        max: *mut i32,
        inherit: u32,
    ) -> i32;
    static mach_task_self_: u32;
    fn clock_gettime(clock: u32, tp: *mut [i64; 2]) -> i32;
}

/// The CPU time of the calling thread, in nanoseconds (CLOCK_THREAD_CPUTIME_ID).
pub fn thread_cpu_ns() -> u64 {
    let mut t = [0i64; 2];
    // SAFETY: CLOCK_THREAD_CPUTIME_ID (16) writes one timespec.
    let r = unsafe { clock_gettime(16, &mut t) };
    assert_eq!(r, 0, "clock_gettime");
    t[0] as u64 * 1_000_000_000 + t[1] as u64
}

/// The counter's frequency, the same register the guest reads.
pub fn counter_frequency() -> u64 {
    let v: u64;
    // SAFETY: CNTFRQ_EL0 is readable at EL0 on macOS.
    unsafe { std::arch::asm!("mrs {}, cntfrq_el0", out(reg) v) };
    v
}

pub const PROT_READ: i32 = 1;
pub const PROT_WRITE: i32 = 2;
pub const MAP_SHARED: i32 = 1;
pub const MAP_PRIVATE: i32 = 2;
pub const MAP_ANON: i32 = 0x1000;
pub const MADV_DONTNEED: i32 = 4;
pub const MADV_FREE: i32 = 5;
pub const MADV_FREE_REUSABLE: i32 = 7;
pub const MADV_FREE_REUSE: i32 = 8;

pub const HV_READ: u64 = 1;
pub const HV_RWX: u64 = 0b111;
pub const HV_RW: u64 = 0b011;

/// The control block the guest reads its mode from and writes its results to.
pub const CTRL: u64 = 0x403C_0000;
const MBOX: u64 = 0x4000_8000;
const RING: u64 = 0x4000_9000;
/// The first address of the extra regions, after the 4 MiB of spike 1's layout.
pub const REGION_B: u64 = BASE + SIZE as u64;
/// A second extra region, for a clone beside its source.
pub const REGION_C: u64 = 0x6000_0000;

pub const SENTRY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sentry.bin"));
pub const PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/program.elf"));

fn hv(call: &'static str, code: i32) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Hypervisor { call, code })
    }
}

/// The process's physical footprint, the figure macOS charges it, in bytes.
pub fn footprint() -> u64 {
    let mut buf = [0i32; 128];
    let mut count = buf.len() as u32;
    // SAFETY: TASK_VM_INFO (22) writes at most `count` naturals into `buf`.
    let r = unsafe { task_info(mach_task_self_, 22, buf.as_mut_ptr(), &mut count) };
    assert_eq!(r, 0, "task_info");
    let at = 144 / 4;
    (buf[at] as u32 as u64) | ((buf[at + 1] as u32 as u64) << 32)
}

/// Memory from `mmap`, never unmapped: a probe's process ends after one run.
pub fn map_anon(size: usize) -> *mut u8 {
    // SAFETY: an anonymous private mapping, checked.
    let p = unsafe {
        mmap(
            std::ptr::null_mut(),
            size,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON,
            -1,
            0,
        )
    };
    assert!(p as isize != -1, "mmap");
    p.cast()
}

pub fn map_file(fd: i32, size: usize, prot: i32, flags: i32) -> *mut u8 {
    // SAFETY: a mapping of an open file, checked.
    let p = unsafe { mmap(std::ptr::null_mut(), size, prot, flags, fd, 0) };
    assert!(p as isize != -1, "mmap of the file");
    p.cast()
}

pub fn advise(p: *mut u8, size: usize, advice: i32) {
    // SAFETY: the range was mapped by this process.
    let r = unsafe { madvise(p.cast(), size, advice) };
    assert_eq!(r, 0, "madvise {advice}");
}

pub fn mlock_range(p: *mut u8, size: usize) {
    // SAFETY: the range was mapped by this process.
    let r = unsafe { mlock(p.cast(), size) };
    assert_eq!(r, 0, "mlock");
}

pub fn vm_unmap(ipa: u64, size: usize) -> Result<(), Error> {
    // SAFETY: the range was mapped into the VM by this process.
    hv("hv_vm_unmap", unsafe { hv_vm_unmap(ipa, size) })
}

/// Fresh anonymous memory in place of `size` bytes at `p`: what the range held is gone.
pub fn replace_anon(p: *mut u8, size: usize) {
    // SAFETY: MAP_FIXED over a range this process mapped; checked.
    let r = unsafe {
        mmap(
            p.cast(),
            size,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON | 0x10,
            -1,
            0,
        )
    };
    assert_eq!(r as usize, p as usize, "mmap MAP_FIXED");
}

/// Maps the range onto itself, shared: the pages and the VM's mapping stay, the host's page table entries go
/// (ampoule ADR 0071).
pub fn remap_self(p: *mut u8, size: usize) {
    let mut addr = p as u64;
    let (mut cur, mut max) = (0i32, 0i32);
    // SAFETY: VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE (0x4000) onto the same range, no copy, VM_INHERIT_SHARE (0).
    let r = unsafe {
        mach_vm_remap(
            mach_task_self_,
            &mut addr,
            size as u64,
            0,
            0x4000,
            mach_task_self_,
            p as u64,
            0,
            &mut cur,
            &mut max,
            0,
        )
    };
    assert_eq!(r, 0, "mach_vm_remap onto itself");
    assert_eq!(addr, p as u64);
}

/// A copy-on-write copy of `size` bytes at `src`, made by the kernel.
pub fn remap_copy(src: *mut u8, size: usize) -> *mut u8 {
    let mut addr = 0u64;
    let (mut cur, mut max) = (0i32, 0i32);
    // SAFETY: the source range is mapped by this process; VM_FLAGS_ANYWHERE (1), copy, VM_INHERIT_COPY (1).
    let r = unsafe {
        mach_vm_remap(
            mach_task_self_,
            &mut addr,
            size as u64,
            0,
            1,
            mach_task_self_,
            src as u64,
            1,
            &mut cur,
            &mut max,
            1,
        )
    };
    assert_eq!(r, 0, "mach_vm_remap");
    addr as *mut u8
}

/// One VM in this process: spike 1's 4 MiB region, plus the extra regions a probe maps.
pub struct World {
    pub mem: *mut u8,
    /// The ring's host side, which `hvc #5` wakes.
    pub ring: Option<Arc<RingHost>>,
    vcpu: u64,
    exit: *const ExitInfo,
    start: u64,
    entry: u64,
}

/// An extra region: where the guest sees it, its size, and whether EL0 may only read it.
#[derive(Clone, Copy)]
pub struct Extra {
    pub ipa: u64,
    pub size: usize,
    pub read_only: bool,
}

/// Region A as a slice.
///
/// # Safety
/// `mem` is region A: SIZE bytes from `map_anon`, never unmapped, and no other slice of it is alive.
unsafe fn mem_a<'a>(mem: *mut u8) -> &'a mut [u8] {
    // SAFETY: as the caller promises.
    unsafe { std::slice::from_raw_parts_mut(mem, SIZE) }
}

/// Loads the sentry, the tables (with the extra regions' blocks) and the program into region A.
///
/// # Safety
/// `mem` is region A: SIZE bytes from `map_anon`, never unmapped, and the vCPU is not running.
pub unsafe fn prepare(
    mem: *mut u8,
    extras: &[Extra],
    mode: u64,
    args: &[u64],
) -> Result<(u64, u64), Error> {
    // SAFETY: `mem` is region A, as the caller promises.
    let m = unsafe { mem_a(mem) };
    load_sentry(SENTRY, m)?;
    let start = SENTRY_BASE + start_offset(SENTRY).ok_or(Error::SentryTooLarge)?;
    build_tables(m);
    let l2 = (TABLES + 0x1000 - BASE) as usize;
    for x in extras {
        assert!(x.ipa >= REGION_B && x.ipa + x.size as u64 <= 0x8000_0000);
        assert!(x.size % (2 << 20) == 0);
        let ap = if x.read_only { 3 << 6 } else { 1 << 6 };
        for b in 0..x.size / (2 << 20) {
            let ipa = x.ipa + (b as u64) * (2 << 20);
            let d = ipa | (1 << 10) | (3 << 8) | ap | (1 << 53) | (1 << 54) | 1;
            let i = ((ipa - BASE) >> 21) as usize;
            m[l2 + i * 8..l2 + i * 8 + 8].copy_from_slice(&d.to_le_bytes());
        }
    }
    let entry = load_elf(PROGRAM, m)?;
    let c = (CTRL - BASE) as usize;
    m[c..c + 56 * 8].fill(0);
    m[c..c + 8].copy_from_slice(&mode.to_le_bytes());
    for (i, a) in args.iter().enumerate() {
        m[c + 8 + i * 8..c + 16 + i * 8].copy_from_slice(&a.to_le_bytes());
    }
    for off in [MBOX, RING] {
        let o = (off - BASE) as usize;
        m[o..o + 0x100].fill(0);
    }
    Ok((start, entry))
}

/// Result `i` the guest wrote into the control block.
///
/// # Safety
/// As for [`prepare`].
pub unsafe fn result(mem: *mut u8, i: usize) -> u64 {
    let c = (CTRL - BASE) as usize + 64 + i * 8;
    // SAFETY: `mem` is region A, as the caller promises.
    u64::from_le_bytes(unsafe { mem_a(mem) }[c..c + 8].try_into().expect("8-byte slice"))
}

pub fn vm_create() -> Result<(), Error> {
    // SAFETY: one VM per process; the caller destroys it before creating another.
    hv("hv_vm_create", unsafe {
        hv_vm_create(std::ptr::null_mut())
    })
}

pub fn vm_destroy() {
    // SAFETY: the VM's vCPUs are destroyed first.
    unsafe { hv_vm_destroy() };
}

pub fn vm_map(p: *mut u8, ipa: u64, size: usize, flags: u64) -> Result<(), Error> {
    // SAFETY: the memory stays mapped in the process for the VM's life.
    hv("hv_vm_map", unsafe {
        hv_vm_map(p.cast(), ipa, size, flags)
    })
}

impl World {
    /// Creates the vCPU on this thread.
    pub fn new(mem: *mut u8) -> Result<World, Error> {
        let mut vcpu = 0u64;
        let mut exit: *const ExitInfo = std::ptr::null();
        // SAFETY: the vCPU is used on this thread only.
        hv("hv_vcpu_create", unsafe {
            hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut())
        })?;
        Ok(World {
            mem,
            ring: None,
            vcpu,
            exit,
            start: 0,
            entry: 0,
        })
    }

    pub fn destroy(self) {
        // SAFETY: the vCPU belongs to this thread.
        unsafe { hv_vcpu_destroy(self.vcpu) };
    }

    /// Sets every register for a run from the program's entry, as spike 1 does.
    pub fn reset(&mut self, start: u64, entry: u64) -> Result<(), Error> {
        self.start = start;
        self.entry = entry;
        // Spike 1's SCTLR_EL1, and DZE (bit 14), so the program may zero a block with `dc zva`.
        const SCTLR: u64 =
            0x30d0_0800 | 1 | (1 << 2) | (1 << 12) | (1 << 14) | (1 << 16) | (1 << 18);
        const TCR: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (1 << 32);
        let regs: [(u16, u64); 11] = [
            (0xc510, 0xff),         // MAIR_EL1
            (0xc102, TCR),          // TCR_EL1
            (0xc100, TABLES),       // TTBR0_EL1
            (0xc600, SENTRY_BASE),  // VBAR_EL1
            (0xc082, 3 << 20),      // CPACR_EL1
            (0xc708, 0b11),         // CNTKCTL_EL1
            (0xe208, SENTRY_STACK), // SP_EL1
            (0xc208, USER_STACK),   // SP_EL0
            (0xc201, entry),        // ELR_EL1
            (0xc200, 0x3c0),        // SPSR_EL1
            (0xc080, SCTLR),        // SCTLR_EL1
        ];
        for (r, v) in regs {
            // SAFETY: the vCPU belongs to this thread.
            hv("hv_vcpu_set_sys_reg", unsafe {
                hv_vcpu_set_sys_reg(self.vcpu, r, v)
            })?;
        }
        // SAFETY: as above.
        unsafe {
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(self.vcpu, 31, start))?;
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(self.vcpu, 34, 0x3c5))?;
        }
        Ok(())
    }

    fn get(&self, r: u32) -> u64 {
        let mut v = 0;
        // SAFETY: the vCPU belongs to this thread.
        unsafe { hv_vcpu_get_reg(self.vcpu, r, &mut v) };
        v
    }

    /// Runs to `exit_group`. `checkpoint` is called with the phase the guest gives to call 1003.
    pub fn run(&mut self, checkpoint: &mut dyn FnMut(u64)) -> Result<Stats, Error> {
        let mut s = Stats::default();
        let t = Instant::now();
        loop {
            // SAFETY: the vCPU belongs to this thread; `exit` is valid for its life.
            let info = unsafe {
                hv("hv_vcpu_run", hv_vcpu_run(self.vcpu))?;
                &*self.exit
            };
            s.exits += 1;
            let ec = info.syndrome >> 26;
            if info.reason != 1 || ec != 0x16 {
                return Err(Error::GuestFault {
                    kind: info.syndrome,
                    esr: info.syndrome,
                    elr: self.get(31),
                    far: info.virtual_address,
                });
            }
            match info.syndrome & 0xffff {
                0 => {
                    let nr = self.get(8);
                    let x0 = self.get(0);
                    let _ = (self.get(1), self.get(2));
                    match nr {
                        173 => {
                            if x0 == 0x8400_0000 || x0 == 0x8000_0000 {
                                s.smccc_seen += 1;
                            }
                        }
                        1003 => checkpoint(x0),
                        93 | 94 => {
                            s.run_us = t.elapsed().as_secs_f64() * 1e6;
                            return Ok(s);
                        }
                        nr => return Err(Error::UnknownCall { nr }),
                    }
                    // SAFETY: the vCPU belongs to this thread.
                    hv("hv_vcpu_set_reg", unsafe {
                        hv_vcpu_set_reg(self.vcpu, 0, 0)
                    })?;
                }
                3 => {
                    // SAFETY: the world's `mem` is region A, and the vCPU is stopped.
                    let m = unsafe { mem_a(self.mem) };
                    let o = (MBOX - BASE) as usize;
                    let nr = u64::from_le_bytes(m[o..o + 8].try_into().expect("8-byte slice"));
                    if nr != 1000 {
                        return Err(Error::UnknownCall { nr });
                    }
                    m[o + 32..o + 40].copy_from_slice(&0u64.to_le_bytes());
                }
                4 => {
                    if self.get(0) == 0x8400_0000 {
                        s.smccc_seen += 1;
                    }
                }
                5 => match &self.ring {
                    Some(r) => r.wake(),
                    None => return Err(Error::UnknownCall { nr: 1002 }),
                },
                imm => {
                    return Err(Error::GuestFault {
                        kind: imm,
                        esr: info.syndrome,
                        elr: self.get(31),
                        far: info.virtual_address,
                    });
                }
            }
        }
    }
}

/// What a run gave beside the guest's results.
#[derive(Default, Debug)]
pub struct Stats {
    pub exits: u64,
    pub run_us: f64,
    /// System calls with an SMCCC-like first argument that reached the host.
    pub smccc_seen: u64,
}

/// What `hvc #5` does when the guest finds the poller parked.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Answer {
    /// Wakes the poller, which answers.
    Wake,
    /// Answers on the vCPU's thread, then wakes the poller.
    Inline,
    /// Answers on the vCPU's thread, and wakes the poller only when the last `hvc #5` came within its spin time.
    Lazy,
}

/// The ring's words in region A, and how a parked host thread is woken.
pub struct RingHost {
    req: &'static AtomicU64,
    arg: &'static AtomicU64,
    resp: &'static AtomicU64,
    val: &'static AtomicU64,
    parked: &'static AtomicU64,
    /// The last sequence number answered, by either thread.
    last: AtomicU64,
    answered: AtomicU64,
    /// What `hvc #5` does.
    answer: Answer,
    /// For [`Answer::Lazy`]: the poller's spin time, and when the last `hvc #5` came, in ns from `epoch`.
    window_ns: u64,
    last_wake_ns: AtomicU64,
    epoch: Instant,
    thread: std::sync::OnceLock<std::thread::Thread>,
}

// SAFETY: the ring's words are in region A, which outlives the poller and every world that uses it.
unsafe impl Send for RingHost {}
// SAFETY: as above; every field is atomic or set once.
unsafe impl Sync for RingHost {}

impl RingHost {
    /// Answers request `s` with `arg + 1`, unless the other thread has.
    fn answer(&self, s: u64) {
        let l = self.last.load(Ordering::Acquire);
        if s != l
            && self
                .last
                .compare_exchange(l, s, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            self.val
                .store(self.arg.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
            self.resp.store(s, Ordering::Release);
            self.answered.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// `hvc #5`: the guest found the poller parked.
    fn wake(&self) {
        if self.answer != Answer::Wake {
            self.answer(self.req.load(Ordering::SeqCst));
        }
        if self.answer == Answer::Lazy {
            let now = self.epoch.elapsed().as_nanos() as u64;
            let before = self.last_wake_ns.swap(now, Ordering::Relaxed);
            if now.saturating_sub(before) > self.window_ns {
                return;
            }
        }
        self.parked.store(0, Ordering::SeqCst);
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }
}

/// The host side of the ring: polls the request's sequence number and answers `arg + 1`. With a spin time, it
/// parks after that long with no request, and the guest wakes it with `hvc #5`.
pub struct Poller {
    stop: &'static AtomicBool,
    pub host: Arc<RingHost>,
    handle: std::thread::JoinHandle<PollerStats>,
}

/// What the poller's thread did.
#[derive(Debug, Default)]
pub struct PollerStats {
    pub answered: u64,
    pub parks: u64,
    pub cpu_ns: u64,
    pub wall_ns: u64,
}

impl Poller {
    /// A poller that never parks.
    pub fn start(mem: *mut u8) -> Poller {
        Poller::start_with(mem, None, Answer::Wake)
    }

    pub fn start_with(mem: *mut u8, spin: Option<Duration>, answer: Answer) -> Poller {
        let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
        let ring = mem.wrapping_add((RING - BASE) as usize);
        // SAFETY: the ring's words are 8-byte aligned, inside region A, which is never unmapped, and the guest
        // uses them atomically.
        let host = Arc::new(unsafe {
            RingHost {
                req: &*(ring as *const AtomicU64),
                arg: &*(ring.add(8) as *const AtomicU64),
                resp: &*(ring.add(64) as *const AtomicU64),
                val: &*(ring.add(72) as *const AtomicU64),
                parked: &*(ring.add(128) as *const AtomicU64),
                last: AtomicU64::new(0),
                answered: AtomicU64::new(0),
                answer,
                window_ns: spin.map_or(0, |d| d.as_nanos() as u64),
                last_wake_ns: AtomicU64::new(0),
                epoch: Instant::now(),
                thread: std::sync::OnceLock::new(),
            }
        });
        let h = host.clone();
        let handle = std::thread::spawn(move || {
            let t0 = Instant::now();
            let cpu0 = thread_cpu_ns();
            let mut parks = 0;
            let mut idle = Instant::now();
            let mut spins = 0u32;
            while !stop.load(Ordering::Relaxed) {
                let s = h.req.load(Ordering::Acquire);
                if s != h.last.load(Ordering::Acquire) {
                    h.answer(s);
                    idle = Instant::now();
                    continue;
                }
                spins = spins.wrapping_add(1);
                if let Some(limit) = spin
                    && spins.is_multiple_of(64)
                    && idle.elapsed() >= limit
                {
                    h.parked.store(1, Ordering::SeqCst);
                    if h.req.load(Ordering::SeqCst) != h.last.load(Ordering::SeqCst)
                        || stop.load(Ordering::SeqCst)
                    {
                        h.parked.store(0, Ordering::SeqCst);
                        continue;
                    }
                    parks += 1;
                    std::thread::park();
                    h.parked.store(0, Ordering::SeqCst);
                    idle = Instant::now();
                    continue;
                }
                std::hint::spin_loop();
            }
            PollerStats {
                answered: h.answered.load(Ordering::Relaxed),
                parks,
                cpu_ns: thread_cpu_ns() - cpu0,
                wall_ns: t0.elapsed().as_nanos() as u64,
            }
        });
        host.thread.set(handle.thread().clone()).expect("poller thread set once");
        Poller { stop, host, handle }
    }

    pub fn stop(self) -> PollerStats {
        self.stop.store(true, Ordering::SeqCst);
        self.handle.thread().unpark();
        self.handle.join().expect("poller thread join")
    }
}
