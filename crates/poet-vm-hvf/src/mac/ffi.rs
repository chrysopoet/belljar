//! Low-level Hypervisor.framework, libc, and Mach FFI bindings, constants, and register helpers.

use std::arch::asm;
use std::ffi::c_void;

use poet_vm::{Cancel, Error, World, boundary};
use poet_vm_image::layer::Capacity;
use poet_vm_linux::caps::Caps;

use crate::batch::Span;
use crate::layout::{CONTROL, HOST_PAGE, SENTRY_BASE, TABLES, WORLD_CPUS};
use crate::snapshot::{self, State};

/// The sentry, a flat binary built by `build.rs`.
pub(super) const SENTRY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sentry.bin"));

/// The SHA-256 of the sentry: what a snapshot records of the build that made it, so a clone
/// refuses one another sentry made, whose code and data it would run.
pub(super) fn sentry_digest() -> [u8; 32] {
    use sha2::{Digest, Sha256};
    static DIGEST: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    *DIGEST.get_or_init(|| Sha256::digest(SENTRY).into())
}

/// The magic the sentry checks in the control block, and the layout the sentry reads.
pub(super) const MAGIC_CONTROL: u64 = 0x424a_4354_524c_0001;
pub(super) const MAGIC_RESULT: u64 = 0x424a_5245_5355_4c54;

#[repr(C)]
pub(super) struct ExitInfo {
    pub(super) reason: u32,
    pub(super) syndrome: u64,
    pub(super) virtual_address: u64,
    pub(super) physical_address: u64,
}

#[link(name = "Hypervisor", kind = "framework")]
unsafe extern "C" {
    pub(super) fn hv_vm_create(config: *mut c_void) -> i32;
    pub(super) fn hv_vm_destroy() -> i32;
    pub(super) fn hv_vm_map(addr: *mut c_void, ipa: u64, size: usize, flags: u64) -> i32;
    pub(super) fn hv_vm_unmap(ipa: u64, size: usize) -> i32;
    pub(super) fn hv_vcpu_create(
        vcpu: *mut u64,
        exit: *mut *const ExitInfo,
        config: *mut c_void,
    ) -> i32;
    pub(super) fn hv_vcpu_destroy(vcpu: u64) -> i32;
    pub(super) fn hv_vcpu_run(vcpu: u64) -> i32;
    pub(super) fn hv_vcpu_set_pending_interrupt(vcpu: u64, kind: u32, pending: bool) -> i32;
    pub(super) fn hv_vcpus_exit(vcpus: *const u64, count: u32) -> i32;
    pub(super) fn hv_vcpu_get_reg(vcpu: u64, reg: u32, value: *mut u64) -> i32;
    pub(super) fn hv_vcpu_set_reg(vcpu: u64, reg: u32, value: u64) -> i32;
    pub(super) fn hv_vcpu_get_sys_reg(vcpu: u64, reg: u16, value: *mut u64) -> i32;
    pub(super) fn hv_vcpu_set_sys_reg(vcpu: u64, reg: u16, value: u64) -> i32;
    pub(super) fn hv_vcpu_get_simd_fp_reg(vcpu: u64, reg: u32, value: *mut [u8; 16]) -> i32;
    // Takes its value in v0, which Rust cannot pass to a foreign function yet; called by
    // `set_simd`, and declared without its arguments.
    pub(super) fn hv_vcpu_set_simd_fp_reg();
}

unsafe extern "C" {
    pub(super) fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        off: i64,
    ) -> *mut c_void;
    pub(super) fn munmap(addr: *mut c_void, len: usize) -> i32;
    pub(super) fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    pub(super) fn mincore(addr: *const c_void, len: usize, vec: *mut u8) -> i32;
    pub(super) fn getentropy(buf: *mut c_void, len: usize) -> i32;
    pub(super) fn sys_icache_invalidate(start: *mut c_void, len: usize);
    pub(super) fn sysctlbyname(
        name: *const u8,
        old: *mut c_void,
        oldlen: *mut usize,
        new: *mut c_void,
        newlen: usize,
    ) -> i32;
}

// Mach, for the remap after a boundary call.
unsafe extern "C" {
    pub(super) fn mach_absolute_time() -> u64;
    pub(super) fn mach_vm_remap(
        target: u32,
        address: *mut u64,
        size: u64,
        mask: u64,
        flags: i32,
        src_task: u32,
        src_address: u64,
        copy: i32,
        cur_protection: *mut i32,
        max_protection: *mut i32,
        inherit: u32,
    ) -> i32;
    pub(super) static mach_task_self_: u32;
}

/// `VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE`: replace the range in place.
const VM_FLAGS_FIXED_OVERWRITE: i32 = 0x4000;
/// `VM_INHERIT_SHARE`: a child process would share these pages, as it does for the mapping.
const VM_INHERIT_SHARE: u32 = 0;

/// The host pages that cover `[at, at + len)` inside a region of `region_len` bytes, as a range of
/// offsets: rounded out to the host's page size, and never past the region.
/// `None` when the range is empty.
pub(super) fn touched_pages(at: usize, len: usize, region_len: usize) -> Option<(usize, usize)> {
    let page = HOST_PAGE as usize;
    if len == 0 {
        return None;
    }
    let start = at & !(page - 1);
    let end = at.checked_add(len)?.checked_add(page - 1)? & !(page - 1);
    let end = end.min(region_len);
    (end > start).then_some((start, end))
}

/// Remaps the host pages a boundary call just read onto themselves, so the host's second charge
/// for them is removed. Runs on the host thread that served the call, before the next
/// call is answered.
/// Remaps the span of a batch, or what a batch holds at the end of a world, onto itself.
/// Called only where the guest is stopped: at an exit of the vCPU, or inside a ring answer before
/// `done`, when the guest waits. The guest never runs while a remap is made.
pub(crate) fn remap_span(base: *mut u8, region_len: usize, span: Span) -> Result<(), Error> {
    remap_host_pages(base, region_len, span.start, span.len)
}

/// Remaps the host pages of `[at, at + len)` in the region at `base` onto themselves.
/// Used by the vCPU's writes and by the ring's answers alike.
pub(crate) fn remap_host_pages(
    base: *mut u8,
    region_len: usize,
    at: usize,
    len: usize,
) -> Result<(), Error> {
    let Some((start, end)) = touched_pages(at, len, region_len) else {
        return Ok(());
    };
    let mut address = base as u64 + start as u64;
    let (mut cur, mut max) = (0i32, 0i32);
    // SAFETY: the range lies inside `region`, which this process maps. The remap replaces the range
    // with the same pages (no copy), so the contents are unchanged. The VM is not running.
    let code = unsafe {
        mach_vm_remap(
            mach_task_self_,
            &mut address,
            (end - start) as u64,
            0,
            VM_FLAGS_FIXED_OVERWRITE,
            mach_task_self_,
            base as u64 + start as u64,
            0,
            &mut cur,
            &mut max,
            VM_INHERIT_SHARE,
        )
    };
    if code != 0 {
        return Err(Error::Host {
            call: "mach_vm_remap",
        });
    }
    Ok(())
}

/// `MADV_FREE_REUSABLE`: the host's pages may be taken back, and the process's footprint no longer
/// counts them.
pub(super) const MADV_FREE_REUSABLE: i32 = 7;
/// The warm reserve of a world: free memory kept mapped up to this, given back above it (the owner's
/// choice of 2026-12-10).
pub const WARM_RESERVE: u64 = 64 << 20;
pub(super) const BLOCK: u64 = 2 << 20;

pub(super) const PROT_READ: i32 = 1;
pub(super) const PROT_WRITE: i32 = 2;
pub(super) const MAP_PRIVATE: i32 = 2;
pub(super) const MAP_FIXED: i32 = 0x10;

/// What a world's layer can hold: rows, path bytes, extents and data pages. A constant
/// of the adapter: what is not used costs nothing but the tables the layer clears when it makes
/// the layer. A folder moved in the layer takes a new row for each entry under it, so the rows
/// hold a toolchain's tree twice, as its installer unpacks it and moves it into place. The data
/// pages (4 GiB) are no table: a page costs nothing until the world writes it.
pub const LAYER_CAPACITY: Capacity = Capacity {
    entries: 1 << 17,
    path_bytes: 4 << 20,
    extents: 1 << 16,
    data_pages: 1 << 18,
};
/// The data pages of 16 KiB a layer keeps in memory before a write asks for a spill: 64 MiB.
pub const LAYER_BUDGET: u32 = 4096;
pub(super) const MAP_ANON: i32 = 0x1000;
pub(super) const HV_MEMORY_READ: u64 = 1 << 0;
/// Instruction fetch: the program runs code from the image's pages.
pub(super) const HV_MEMORY_EXEC: u64 = 1 << 2;
pub(super) const HV_MEMORY_RWX: u64 = 0b111;
pub(super) const EXIT_EXCEPTION: u32 = 1;
/// The run was stopped by `hv_vcpus_exit`.
pub(super) const EXIT_CANCELED: u32 = 0;
pub(super) const EC_HVC64: u64 = 0x16;
pub(super) const MDSCR_EL1: u16 = 0x8012;
pub(super) const EC_SHIFT: u32 = 26;

pub(super) const X0: u32 = 0;
pub(super) const X30: u32 = 30;
pub(super) const PC: u32 = 31;
pub(super) const FPCR: u32 = 32;
pub(super) const FPSR: u32 = 33;
pub(super) const CPSR: u32 = 34;

pub(super) const SCTLR_EL1: u16 = 0xc080;
pub(super) const CPACR_EL1: u16 = 0xc082;
pub(super) const TTBR0_EL1: u16 = 0xc100;
pub(super) const TCR_EL1: u16 = 0xc102;
pub(super) const SPSR_EL1: u16 = 0xc200;
pub(super) const ELR_EL1: u16 = 0xc201;
pub(super) const SP_EL0: u16 = 0xc208;

pub(super) const FAR_EL1: u16 = 0xc300;
pub(super) const ESR_EL1: u16 = 0xc290;
pub(super) const MAIR_EL1: u16 = 0xc510;
pub(super) const VBAR_EL1: u16 = 0xc600;
pub(super) const CNTKCTL_EL1: u16 = 0xc708;
pub(super) const SP_EL1: u16 = 0xe208;
pub(super) const TPIDR_EL1: u16 = 0xc684;
pub(super) const TPIDR_EL0: u16 = 0xde82;
/// Where the sentry copies the frame of a thread's `clone`, 256 bytes a slot.
pub(super) const CLONE_FRAMES: u64 = 0x4010_2000;
/// The CPUs the program is told of.
pub(super) const CONTROL_CPUS: u64 = CONTROL + 120;
/// How often the world's first thread stops the vCPUs still running once the world has ended.
pub(super) const STOP_EVERY: std::time::Duration = std::time::Duration::from_millis(1);
pub(super) const EAGAIN: i64 = 11;
pub(super) const EINTR: i64 = 4;
pub(super) const EFAULT: i64 = 14;
pub(super) const EINVAL: i64 = 22;
pub(super) const ETIMEDOUT: i64 = 110;

pub(super) const ID_AA64MMFR1_EL1: u16 = 0xc039;
pub(super) const ID_AA64PFR0_EL1: u16 = 0xc020;
pub(super) const ID_AA64ISAR0_EL1: u16 = 0xc030;
pub(super) const ID_AA64ISAR1_EL1: u16 = 0xc031;
/// `AT_HWCAP` and `AT_HWCAP2` for the sentry's `execve`, after the CPUs.
pub(super) const CONTROL_CAPS: u64 = CONTROL + 128;
/// The host's wall clock at the run's start, in nanoseconds since the Unix epoch.
pub(super) const CONTROL_EPOCH: u64 = CONTROL + 56;
/// 1 in a deterministic world, then the memory it is told of, in bytes (ADR h5d2).
pub(super) const CONTROL_DETERMINISTIC: u64 = CONTROL + 144;
/// 1 when the world has a boundary port of its caller's (ADR nz4h).
pub(super) const CONTROL_BOUNDARY: u64 = CONTROL + 168;
/// The standard streams the caller gave as links, a bit each for descriptors 0 to 2, in the next
/// byte those of them that are sockets (ADR hf8d), and in the third those that are terminals
/// (ADR hku3).
pub(super) const CONTROL_STREAMS: u64 = CONTROL + 176;
/// The first program's working folder: the address of its path in the stack's top block and its
/// length, or zeroes for the root (ADR hf8d).
pub(super) const CONTROL_DIR: u64 = CONTROL + 184;
/// The signals the caller sends from outside the world, a bit each, which the host sets and the
/// sentry takes (ADR hku3).
pub(super) const CONTROL_OUTSIDE: u64 = CONTROL + 200;
/// 1 once the sentry found no block left for the world (ADR 2qux).
pub(super) const CONTROL_MEMORY_OUT: u64 = CONTROL + 208;
/// The image's own length, where its base starts in the image's range, and the base's length:
/// zeroes but the first for an image with no base (ADR kpw8).
pub(super) const CONTROL_BASE: u64 = CONTROL + 216;
/// The number of the image's shared images, whose places in the image's range are at
/// `layout::SHARED_TABLE` (ADR kpw8).
pub(super) const CONTROL_SHARED: u64 = CONTROL + 240;
// Final control word, immediately before RESULT. Set only for a new compact layer.
pub(super) const CONTROL_COMPACT: u64 = CONTROL + 248;
/// The wall clock's start in a deterministic world: 2000-01-01T00:00:00Z.
pub(super) const DET_EPOCH_NS: u64 = 946_684_800 * 1_000_000_000;
/// The CPUs a deterministic world is told of: its threads run one at a time.
pub(super) const DET_CPUS: u64 = 1;
/// The memory a deterministic world is told of.
pub(super) const DET_RAM: u64 = 4 << 30;
/// The processor features a deterministic world is told of: the floating point and Advanced
/// SIMD every aarch64 processor has (`HWCAP_FP`, `HWCAP_ASIMD`).
const DET_CAPS: Caps = Caps {
    hwcap: 0b11,
    hwcap2: 0,
};

/// T0SZ 25 (39-bit), walks cached write-back, inner shareable, 4 KiB granule, no TTBR1 walks,
/// 36-bit physical addresses.
const TCR: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (1 << 32);

/// What ends a run from outside and decides its crossings: the world's cancel and boundary port.
#[derive(Clone, Copy)]
pub(super) struct Ends<'a> {
    pub(super) cancel: Option<&'a Cancel>,
    pub(super) boundary: &'a boundary::Port,
    /// The standard streams the caller gave (ADR hf8d).
    pub(super) streams: Option<&'a poet_vm::Streams>,
    /// What sends signals into the world from outside (ADR hku3).
    pub(super) signals: Option<&'a poet_vm::Signaller>,
}

impl<'a> Ends<'a> {
    pub(super) fn of(world: &'a World) -> Ends<'a> {
        Ends {
            cancel: world.cancel.as_ref(),
            boundary: &world.boundary,
            streams: world.streams.as_ref(),
            signals: world.signals.as_ref(),
        }
    }
}

/// How a world runs: with the ring, or deterministic with a seed.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Mode {
    pub(super) turn_time: u64,
    pub(super) clone_probe: Option<fn(&'static str)>,
    pub(super) ring: bool,
    pub(super) seed: Option<u64>,
}

impl Mode {
    /// The mode of `world` on a platform whose ring is `ring`: a deterministic world has none.
    pub(super) fn of(world: &World, ring: bool) -> Mode {
        Mode {
            turn_time: 0,
            clone_probe: None,
            ring: ring && world.deterministic.is_none(),
            seed: world.deterministic,
        }
    }

    /// The processor features the program is told of: the machine's, or the fixed ones.
    pub(super) fn caps(self, machine: Caps) -> Caps {
        if self.seed.is_some() {
            DET_CAPS
        } else {
            machine
        }
    }

    /// Whether the program may read the counter itself.
    pub(super) fn counter_el0(self) -> bool {
        self.seed.is_none()
    }
}

/// The random bytes of a deterministic world: SplitMix64 from its seed. Not secret.
pub(super) struct Seeded(pub(super) u64);

impl Seeded {
    pub(super) fn new(seed: u64) -> Seeded {
        Seeded(seed)
    }

    pub(super) fn fill(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(8) {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            chunk.copy_from_slice(&z.to_le_bytes()[..chunk.len()]);
        }
    }
}

/// Fills `buf` with random bytes from the system, with `getentropy`, 256 bytes a call: opening
/// `/dev/urandom` cost about 34 us of a world's start.
pub(super) fn getrandom(buf: &mut [u8]) -> Result<(), Error> {
    for chunk in buf.chunks_mut(256) {
        // SAFETY: the chunk is valid for writes of its length, which is at most 256 bytes.
        if unsafe { getentropy(chunk.as_mut_ptr().cast(), chunk.len()) } != 0 {
            return Err(Error::Host {
                call: "reading random bytes",
            });
        }
    }
    Ok(())
}

pub(super) fn hv(call: &'static str, code: i32) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Hypervisor { call, code })
    }
}

pub(super) fn round_up(n: u64, to: u64) -> u64 {
    n.div_ceil(to) * to
}

/// The CPUs a world is told of: the host's, at most [`WORLD_CPUS`].
pub fn world_cpus() -> u64 {
    host_cpus().min(WORLD_CPUS)
}

/// The CPUs the host has, from `hw.activecpu`; 1 when it cannot say.
pub(super) fn host_cpus() -> u64 {
    let mut n: i32 = 0;
    let mut len = std::mem::size_of::<i32>();
    // SAFETY: the name is NUL-terminated and the output fits an i32, which `hw.activecpu` is.
    let r = unsafe {
        sysctlbyname(
            c"hw.activecpu".as_ptr().cast(),
            (&mut n as *mut i32).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if r != 0 || n < 1 { 1 } else { n as u64 }
}

/// Makes code the host wrote at `bytes` visible to the guest's instruction fetches: the
/// data cache is cleaned to the point of unification and the instruction cache invalidated, by
/// address, on every core. The guest's own invalidation at the program's start cannot clean a
/// line that is dirty in the host core's data cache.
pub(super) fn host_wrote_code(bytes: &mut [u8]) {
    // SAFETY: cache maintenance over memory this process owns; no data changes.
    unsafe { sys_icache_invalidate(bytes.as_mut_ptr().cast(), bytes.len()) };
}

/// Stops the runs of `vcpus`: each returns with `EXIT_CANCELED`. A vCPU that has just ended is
/// ignored by Hypervisor.framework.
pub(super) fn stop(vcpus: &[u64]) {
    // SAFETY: the IDs are of vCPUs of this VM; `hv_vcpus_exit` may be called from any thread.
    unsafe { hv_vcpus_exit(vcpus.as_ptr(), vcpus.len() as u32) };
}

/// Set the virtual IRQ level on the owning thread before guest entry.
pub(super) fn set_irq(vcpu: u64, raised: bool) -> Result<(), Error> {
    // SAFETY: this thread owns the stopped vCPU. HV_INTERRUPT_TYPE_IRQ is zero.
    hv("hv_vcpu_set_pending_interrupt", unsafe {
        hv_vcpu_set_pending_interrupt(vcpu, 0, raised)
    })
}

/// Reads the SIMD register `q` of `vcpu`.
pub(super) unsafe fn get_simd(vcpu: u64, q: u32) -> Result<[u8; 16], Error> {
    let mut v = [0u8; 16];
    // SAFETY: the caller owns the vCPU, on this thread; the value is 16 bytes.
    hv("hv_vcpu_get_simd_fp_reg", unsafe {
        hv_vcpu_get_simd_fp_reg(vcpu, q, &mut v)
    })?;
    Ok(v)
}

/// Sets the SIMD register `q` of `vcpu`. The framework takes the 16 bytes in `v0`, by the C
/// calling convention for a vector, so the call is made here.
pub(super) unsafe fn set_simd(vcpu: u64, q: u32, value: &[u8; 16]) -> Result<(), Error> {
    let code: u64;
    // SAFETY: the C calling convention of `hv_vcpu_set_simd_fp_reg(vcpu, reg, value)`: x0, w1 and
    // v0; every register a C call may change is declared clobbered. The caller owns the vCPU.
    unsafe {
        asm!(
            "ldr q0, [{value}]",
            "bl {f}",
            value = in(reg) value.as_ptr(),
            f = sym hv_vcpu_set_simd_fp_reg,
            inlateout("x0") vcpu => code,
            in("x1") u64::from(q),
            clobber_abi("C"),
        );
    }
    hv("hv_vcpu_set_simd_fp_reg", code as i32)
}

/// The system registers every vCPU of a world starts with.
pub(super) unsafe fn set_system(vcpu: u64, sctlr: u64, counter_el0: bool) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU, on this thread.
    unsafe {
        sys(vcpu, MAIR_EL1, 0xff)?;
        sys(vcpu, TCR_EL1, TCR)?;
        sys(vcpu, TTBR0_EL1, TABLES)?;
        sys(vcpu, VBAR_EL1, SENTRY_BASE)?;
        sys(vcpu, CPACR_EL1, 3 << 20)?;
        // The program reads the counter itself, as on Linux; in a deterministic world a read of it
        // traps, and so is the program's fault, not a value that changes from run to run.
        sys(vcpu, CNTKCTL_EL1, if counter_el0 { 0b11 } else { 0 })?;
        sys(vcpu, SCTLR_EL1, sctlr)
    }
}

/// Enable software stepping at EL0 only. EL1 masks debug exceptions and owns the sentry lock.
pub(super) fn step_user(vcpu: u64) -> Result<(), Error> {
    const SS: u64 = 1 << 21;
    const D: u64 = 1 << 9;
    // SAFETY: the owner has stopped the vCPU. If it is in EL1, change only its return state.
    unsafe {
        let status = get(vcpu, CPSR);
        if status & 0xf == 0 {
            hv(
                "hv_vcpu_set_reg",
                hv_vcpu_set_reg(vcpu, CPSR, (status | SS) & !D),
            )
        } else {
            sys(vcpu, SPSR_EL1, (get_sys(vcpu, SPSR_EL1) | SS) & !D)
        }
    }
}

/// The system registers a snapshot keeps, in the order of [`State::sys`].
const KEPT_SYS: [u16; snapshot::SYS] = [
    SP_EL0, SP_EL1, ELR_EL1, SPSR_EL1, TTBR0_EL1, TPIDR_EL0, TPIDR_EL1,
];

/// The registers of `vcpu`, stopped at a forwarded call in thread slot `slot`: what a clone
/// starts from. The fields of the world are left for the caller.
pub(super) unsafe fn capture(vcpu: u64, slot: u32) -> Result<State, Error> {
    // SAFETY: the caller owns the vCPU, stopped on this thread.
    unsafe {
        let mut simd = [[0u8; 16]; 32];
        for (q, v) in (0u32..).zip(simd.iter_mut()) {
            *v = get_simd(vcpu, q)?;
        }
        Ok(State {
            image_digest: [0; 32],
            sentry_digest: [0; 32],
            image_len: 0,
            pool_len: 0,
            hwcap: 0,
            hwcap2: 0,
            sctlr: 0,
            warm_reserve: 0,
            counter: mach_absolute_time(),
            deterministic: None,
            slot,
            regs: std::array::from_fn(|r| get(vcpu, r as u32)),
            pc: get(vcpu, PC),
            cpsr: get(vcpu, CPSR),
            fpcr: get(vcpu, FPCR),
            fpsr: get(vcpu, FPSR),
            sys: KEPT_SYS.map(|r| get_sys(vcpu, r)),
            simd,
        })
    }
}

/// Sets `vcpu`'s registers to a snapshot's: the platform's system registers, then the thread's.
pub(super) unsafe fn restore(vcpu: u64, state: &State, sctlr: u64) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU, on this thread.
    unsafe {
        set_system(vcpu, sctlr, state.deterministic.is_none())?;
        for (r, v) in KEPT_SYS.iter().zip(state.sys) {
            sys(vcpu, *r, v)?;
        }
        for (r, &v) in (X0..=X30).zip(state.regs.iter()) {
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, r, v))?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPCR, state.fpcr))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPSR, state.fpsr))?;
        for (q, v) in (0u32..).zip(state.simd.iter()) {
            set_simd(vcpu, q, v)?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, state.pc))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, state.cpsr))
    }
}

pub(super) unsafe fn sys(vcpu: u64, reg: u16, value: u64) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU.
    hv("hv_vcpu_set_sys_reg", unsafe {
        hv_vcpu_set_sys_reg(vcpu, reg, value)
    })
}

pub(super) unsafe fn get_sys(vcpu: u64, reg: u16) -> u64 {
    let mut v = 0;
    // SAFETY: the caller owns the vCPU.
    unsafe { hv_vcpu_get_sys_reg(vcpu, reg, &mut v) };
    v
}

pub(super) unsafe fn get(vcpu: u64, reg: u32) -> u64 {
    let mut v = 0;
    // SAFETY: the caller owns the vCPU.
    unsafe { hv_vcpu_get_reg(vcpu, reg, &mut v) };
    v
}
