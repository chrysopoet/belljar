//! The run on Hypervisor.framework: one VM, one vCPU, one region of memory.

use std::ffi::c_void;
use std::time::Instant;

use crate::{
    Answer, BASE, BIG_IPA, BIG_SIZE, EXTRA_IPA, EXTRA_SIZE, Error, Granule, MAGIC, SENTRY,
    SENTRY_BASE, SENTRY_STACK, SIZE, TABLES, USER_STACK, answer, build_tables, build_tables_16k,
    build_tables_big, build_tables_extra, load_elf, load_sentry, start_offset, tcr,
};

#[repr(C)]
struct ExitInfo {
    reason: u32,
    syndrome: u64,
    virtual_address: u64,
    physical_address: u64,
}

#[link(name = "Hypervisor", kind = "framework")]
unsafe extern "C" {
    fn hv_vm_create(config: *mut c_void) -> i32;
    fn hv_vm_destroy() -> i32;
    fn hv_vm_map(addr: *mut c_void, ipa: u64, size: usize, flags: u64) -> i32;
    fn hv_vcpu_create(vcpu: *mut u64, exit: *mut *const ExitInfo, config: *mut c_void) -> i32;
    fn hv_vcpu_destroy(vcpu: u64) -> i32;
    fn hv_vcpu_run(vcpu: u64) -> i32;
    fn hv_vcpu_get_reg(vcpu: u64, reg: u32, value: *mut u64) -> i32;
    fn hv_vcpu_set_reg(vcpu: u64, reg: u32, value: u64) -> i32;
    fn hv_vcpu_get_sys_reg(vcpu: u64, reg: u16, value: *mut u64) -> i32;
    fn hv_vcpu_set_sys_reg(vcpu: u64, reg: u16, value: u64) -> i32;
    fn hv_sme_config_get_max_svl_bytes(value: *mut usize) -> i32;
    fn hv_vm_config_create() -> *mut c_void;
    fn hv_vm_config_set_ipa_granule(config: *mut c_void, granule: u32) -> i32;
    fn hv_vm_config_get_ipa_granule(config: *mut c_void, granule: *mut u32) -> i32;
    fn hv_vm_config_get_default_ipa_granule(granule: *mut u32) -> i32;
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn os_release(object: *mut c_void);
}

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const MAP_PRIVATE: i32 = 2;
const MAP_ANON: i32 = 0x1000;

const HV_MEMORY_RWX: u64 = 0b111;
const EXIT_EXCEPTION: u32 = 1;
const EC_HVC64: u64 = 0x16;

const X0: u32 = 0;
const X8: u32 = 8;
const PC: u32 = 31;
const CPSR: u32 = 34;

const ID_AA64MMFR0_EL1: u16 = 0xc038;
const ID_AA64PFR1_EL1: u16 = 0xc021;
const SCTLR_EL1: u16 = 0xc080;
const CPACR_EL1: u16 = 0xc082;
const TTBR0_EL1: u16 = 0xc100;
const TCR_EL1: u16 = 0xc102;
const SPSR_EL1: u16 = 0xc200;
const ELR_EL1: u16 = 0xc201;
const SP_EL0: u16 = 0xc208;
const ESR_EL1: u16 = 0xc290;
const FAR_EL1: u16 = 0xc300;
const MAIR_EL1: u16 = 0xc510;
const VBAR_EL1: u16 = 0xc600;
const CNTKCTL_EL1: u16 = 0xc708;
const SP_EL1: u16 = 0xe208;

/// RES1 bits of SCTLR_EL1, then M (MMU), C, I, nTWI and nTWE.
const SCTLR: u64 = 0x30d0_0800 | 1 | (1 << 2) | (1 << 12) | (1 << 16) | (1 << 18);

fn hv(call: &'static str, code: i32) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Hypervisor { call, code })
    }
}

/// What one run gave.
#[derive(Debug, Clone)]
pub struct Run {
    /// What the program wrote to standard output.
    pub output: Vec<u8>,
    /// The status it ended with.
    pub status: u64,
    /// Microseconds from creating the VM to the first instruction of the guest.
    pub setup_us: f64,
    /// Microseconds from the first instruction to `exit_group`.
    pub run_us: f64,
    /// Exits to the host during the run.
    pub exits: u64,
    /// Whether the CPU offers a 4 KiB granule to the guest.
    pub granule_4k: bool,
}

struct Region(*mut u8, usize);

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: the region was mapped with this size and is no longer used by the VM.
        unsafe { munmap(self.0.cast(), self.1) };
    }
}

fn map_anon(size: usize) -> Result<Region, Error> {
    // SAFETY: an anonymous private mapping; checked below.
    let ptr = unsafe {
        mmap(
            std::ptr::null_mut(),
            size,
            PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANON,
            -1,
            0,
        )
    };
    if ptr as isize == -1 {
        return Err(Error::Hypervisor {
            call: "mmap",
            code: -1,
        });
    }
    Ok(Region(ptr.cast(), size))
}

/// The stage-2 (intermediate physical address) granule the VM is created with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipa {
    /// No configuration: `hv_vm_create` with no config, the framework's default.
    Default,
    /// `HV_IPA_GRANULE_4KB`.
    K4,
    /// `HV_IPA_GRANULE_16KB`.
    K16,
}

/// How a run is set up (ADR 0006, open question 1).
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// CPACR_EL1: bits 21:20 enable FP, 17:16 SVE (ZEN), 25:24 SME (SMEN).
    pub cpacr: u64,
    /// The granule of the guest's own tables.
    pub granule: Granule,
    /// The VM's stage-2 granule.
    pub ipa: Ipa,
    /// Map one 4 KiB page at [`EXTRA_IPA`], from a host address on a 4 KiB boundary that is not a
    /// 16 KiB one, holding [`MAGIC`].
    pub extra: bool,
    /// Map the big region at [`BIG_IPA`] (with 4 KiB guest tables only), and start the program with
    /// this value in `x0`.
    pub big: Option<u64>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            cpacr: 3 << 20,
            granule: Granule::K4,
            ipa: Ipa::Default,
            extra: false,
            big: None,
        }
    }
}

/// What the VM's setup gave, beside the run: each status the hypervisor returned (0 is success).
#[derive(Debug, Clone, Copy, Default)]
pub struct Setup {
    /// The framework's default stage-2 granule: 0 is 4 KiB, 1 is 16 KiB.
    pub default_ipa: u32,
    /// The status of `hv_vm_config_set_ipa_granule`, or `None` with [`Ipa::Default`].
    pub set_ipa: Option<i32>,
    /// The granule the configuration holds after the set, or `None` with [`Ipa::Default`].
    pub config_ipa: Option<u32>,
    /// The status of mapping the extra page, or `None` without one.
    pub extra_map: Option<i32>,
    /// What the guest wrote at byte 8 of the extra page, read by the host after the run.
    pub extra_back: Option<u64>,
}

/// An ID register to mask before the run: the host's value of `reg`, ANDed with `and` and then ORed
/// with `or`, set with `hv_vcpu_set_sys_reg` before the first instruction (belljar ADR 0006, step 3 of ADR 0001).
#[derive(Debug, Clone, Copy)]
pub struct Mask {
    /// The register, in Hypervisor.framework's encoding.
    pub reg: u16,
    /// The bits that stay.
    pub and: u64,
    /// The bits that are added, after the ones that stay.
    pub or: u64,
}

/// What setting one mask did: the status the hypervisor gave, the host's value before, the value
/// asked for, and the value the host reads back.
#[derive(Debug, Clone, Copy)]
pub struct SetOutcome {
    /// The register.
    pub reg: u16,
    /// The status `hv_vcpu_set_sys_reg` returned; 0 is success.
    pub status: i32,
    /// The host's value before the set.
    pub before: u64,
    /// The value asked for.
    pub wanted: u64,
    /// The value the host reads back after the set.
    pub after: u64,
}

/// Runs `program` under the embedded sentry, until it calls `exit_group`, after setting each mask on
/// the vCPU. A refused set does not stop the run: its outcome is returned, and the guest shows what it
/// sees.
pub fn run_with(program: &[u8], masks: &[Mask]) -> Result<(Run, Vec<SetOutcome>), Error> {
    run_with_cpacr(program, masks, 3 << 20)
}

/// [`run_with`], with `CPACR_EL1` set to `cpacr`: bits 21:20 enable FP, bits 17:16 enable SVE (ZEN).
pub fn run_with_cpacr(
    program: &[u8],
    masks: &[Mask],
    cpacr: u64,
) -> Result<(Run, Vec<SetOutcome>), Error> {
    let opts = Options {
        cpacr,
        ..Options::default()
    };
    run_opts(program, masks, opts).0
}

/// [`run_with`], set up as `opts` says, with what the setup gave whatever the run's outcome. A
/// refused map of the extra page does not stop the run: the guest's access shows what happens.
pub fn run_opts(
    program: &[u8],
    masks: &[Mask],
    opts: Options,
) -> (Result<(Run, Vec<SetOutcome>), Error>, Setup) {
    let mut setup = Setup::default();
    let result = run_setup(program, masks, opts, &mut setup);
    (result, setup)
}

fn run_setup(
    program: &[u8],
    masks: &[Mask],
    opts: Options,
    setup: &mut Setup,
) -> Result<(Run, Vec<SetOutcome>), Error> {
    let t0 = Instant::now();
    let region = map_anon(SIZE)?;
    // SAFETY: the mapping is SIZE bytes, readable and writable, and only this function uses it.
    let mem = unsafe { std::slice::from_raw_parts_mut(region.0, SIZE) };
    load_sentry(SENTRY, mem)?;
    let start = SENTRY_BASE + start_offset(SENTRY).ok_or(Error::SentryTooLarge)?;
    match (opts.granule, opts.extra) {
        (Granule::K4, false) if opts.big.is_some() => {
            build_tables_big(mem);
        }
        (Granule::K4, false) => {
            build_tables(mem);
        }
        (Granule::K4, true) => {
            build_tables_extra(mem);
        }
        (Granule::K16, extra) => {
            build_tables_16k(mem, extra);
        }
    }
    let entry = load_elf(program, mem)?;
    // The extra page: 4 KiB into a 16 KiB-aligned host mapping, so on a 4 KiB boundary only.
    let extra = if opts.extra {
        let r = map_anon(0x8000)?;
        // SAFETY: the mapping is 32 KiB; the page is 4 KiB from its start.
        unsafe { r.0.add(0x1000).cast::<u64>().write(MAGIC) };
        Some(r)
    } else {
        None
    };
    let big = match opts.big {
        Some(_) => Some(map_anon(BIG_SIZE)?),
        None => None,
    };
    // SAFETY: the calls follow Hypervisor.framework's contract: one VM per process, a vCPU used
    // only on this thread, memory mapped for the VM's whole life.
    unsafe {
        hv_vm_config_get_default_ipa_granule(&mut setup.default_ipa);
        let config = match opts.ipa {
            Ipa::Default => std::ptr::null_mut(),
            Ipa::K4 | Ipa::K16 => {
                let c = hv_vm_config_create();
                let g = if opts.ipa == Ipa::K4 { 0 } else { 1 };
                setup.set_ipa = Some(hv_vm_config_set_ipa_granule(c, g));
                let mut now = u32::MAX;
                hv_vm_config_get_ipa_granule(c, &mut now);
                setup.config_ipa = Some(now);
                c
            }
        };
        let created = hv_vm_create(config);
        if !config.is_null() {
            os_release(config);
        }
        hv("hv_vm_create", created)?;
        let result = (|| {
            hv(
                "hv_vm_map",
                hv_vm_map(region.0.cast(), BASE, SIZE, HV_MEMORY_RWX),
            )?;
            if let Some(r) = &extra {
                setup.extra_map = Some(hv_vm_map(
                    r.0.add(0x1000).cast(),
                    EXTRA_IPA,
                    EXTRA_SIZE,
                    HV_MEMORY_RWX,
                ));
            }
            if let Some(r) = &big {
                hv(
                    "hv_vm_map",
                    hv_vm_map(r.0.cast(), BIG_IPA, BIG_SIZE, HV_MEMORY_RWX),
                )?;
            }
            let mut vcpu = 0u64;
            let mut exit: *const ExitInfo = std::ptr::null();
            hv(
                "hv_vcpu_create",
                hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            )?;
            if let Some(x0) = opts.big {
                hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, X0, x0))?;
            }
            let mut sets = Vec::with_capacity(masks.len());
            for m in masks {
                // The vCPU belongs to this thread and has not run yet (inside the block's unsafe).
                let before = get_sys(vcpu, m.reg);
                let wanted = (before & m.and) | m.or;
                let status = hv_vcpu_set_sys_reg(vcpu, m.reg, wanted);
                let after = get_sys(vcpu, m.reg);
                sets.push(SetOutcome {
                    reg: m.reg,
                    status,
                    before,
                    wanted,
                    after,
                });
            }
            let r = drive(vcpu, exit, mem, start, entry, t0, opts).map(|run| (run, sets));
            hv_vcpu_destroy(vcpu);
            r
        })();
        hv_vm_destroy();
        if let Some(r) = &extra {
            setup.extra_back = Some(r.0.add(0x1008).cast::<u64>().read());
        }
        result
    }
}

unsafe fn sys(vcpu: u64, reg: u16, value: u64) -> Result<(), Error> {
    // SAFETY: the vCPU belongs to this thread.
    hv("hv_vcpu_set_sys_reg", unsafe {
        hv_vcpu_set_sys_reg(vcpu, reg, value)
    })
}

unsafe fn get_sys(vcpu: u64, reg: u16) -> u64 {
    let mut v = 0;
    // SAFETY: the vCPU belongs to this thread.
    unsafe { hv_vcpu_get_sys_reg(vcpu, reg, &mut v) };
    v
}

unsafe fn get(vcpu: u64, reg: u32) -> u64 {
    let mut v = 0;
    // SAFETY: the vCPU belongs to this thread.
    unsafe { hv_vcpu_get_reg(vcpu, reg, &mut v) };
    v
}

unsafe fn drive(
    vcpu: u64,
    exit: *const ExitInfo,
    mem: &[u8],
    start: u64,
    entry: u64,
    t0: Instant,
    opts: Options,
) -> Result<Run, Error> {
    unsafe {
        let mmfr0 = get_sys(vcpu, ID_AA64MMFR0_EL1);
        let granule_4k = (mmfr0 >> 28) & 0xf != 0xf;
        sys(vcpu, MAIR_EL1, 0xff)?;
        sys(vcpu, TCR_EL1, tcr(opts.granule))?;
        sys(vcpu, TTBR0_EL1, TABLES)?;
        sys(vcpu, VBAR_EL1, SENTRY_BASE)?;
        sys(vcpu, CPACR_EL1, opts.cpacr)?;
        sys(vcpu, CNTKCTL_EL1, 0b11)?;
        sys(vcpu, SP_EL1, SENTRY_STACK)?;
        sys(vcpu, SP_EL0, USER_STACK)?;
        sys(vcpu, ELR_EL1, entry)?;
        sys(vcpu, SPSR_EL1, 0x3c0)?;
        sys(vcpu, SCTLR_EL1, SCTLR)?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, start))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, 0x3c5))?;

        let t1 = Instant::now();
        let setup_us = (t1 - t0).as_secs_f64() * 1e6;
        let mut output = Vec::new();
        let mut exits = 0u64;
        loop {
            hv("hv_vcpu_run", hv_vcpu_run(vcpu))?;
            exits += 1;
            let info = &*exit;
            let ec = info.syndrome >> 26;
            if info.reason != EXIT_EXCEPTION || ec != EC_HVC64 {
                return Err(Error::GuestFault {
                    kind: info.syndrome,
                    esr: get_sys(vcpu, ESR_EL1),
                    elr: get(vcpu, PC),
                    far: info.virtual_address,
                });
            }
            let imm = info.syndrome & 0xffff;
            if imm != 0 {
                return Err(Error::GuestFault {
                    kind: imm,
                    esr: get_sys(vcpu, ESR_EL1),
                    elr: get_sys(vcpu, ELR_EL1),
                    far: get_sys(vcpu, FAR_EL1),
                });
            }
            let nr = get(vcpu, X8);
            let args = [get(vcpu, X0), get(vcpu, 1), get(vcpu, 2)];
            let value = match answer(nr, args)? {
                Answer::Return(v) => v,
                Answer::Write { at, len } => {
                    output.extend_from_slice(&mem[at..at + len]);
                    len as u64
                }
                Answer::Exit(status) => {
                    let run_us = t1.elapsed().as_secs_f64() * 1e6;
                    return Ok(Run {
                        output,
                        status,
                        setup_us,
                        run_us,
                        exits,
                        granule_4k,
                    });
                }
            };
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, X0, value))?;
        }
    }
}

/// What the host reads from a vCPU before any program runs: ID_AA64PFR1_EL1 as the host has it, and
/// CPACR_EL1 as set and as read back (belljar ADR 0006, the SME check).
#[derive(Debug, Clone, Copy)]
pub struct Readings {
    /// ID_AA64PFR1_EL1 as the host reports it.
    pub pfr1: u64,
    /// The CPACR_EL1 value the host set.
    pub cpacr_set: u64,
    /// The CPACR_EL1 value the host reads back after the set.
    pub cpacr_read: u64,
    /// The host's maximum streaming vector length in bytes, or 0 when the framework reports SME as unsupported.
    pub max_svl: u64,
}

/// Creates a VM and one vCPU, sets CPACR_EL1 to `cpacr`, and reads the host's view of ID_AA64PFR1_EL1
/// and of CPACR_EL1. No program runs.
pub fn read_back(cpacr: u64) -> Result<Readings, Error> {
    // SAFETY: the calls follow Hypervisor.framework's contract, as in `run_with_cpacr`.
    unsafe {
        hv("hv_vm_create", hv_vm_create(std::ptr::null_mut()))?;
        let result: Result<Readings, Error> = (|| {
            let mut vcpu = 0u64;
            let mut exit: *const ExitInfo = std::ptr::null();
            hv(
                "hv_vcpu_create",
                hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            )?;
            let pfr1 = get_sys(vcpu, ID_AA64PFR1_EL1);
            sys(vcpu, CPACR_EL1, cpacr)?;
            let cpacr_read = get_sys(vcpu, CPACR_EL1);
            let mut max_svl = 0usize;
            // SAFETY: the out-pointer is a valid usize; a refused call leaves it 0.
            hv_sme_config_get_max_svl_bytes(&mut max_svl);
            hv_vcpu_destroy(vcpu);
            Ok(Readings {
                pfr1,
                cpacr_set: cpacr,
                cpacr_read,
                max_svl: max_svl as u64,
            })
        })();
        hv_vm_destroy();
        result
    }
}
