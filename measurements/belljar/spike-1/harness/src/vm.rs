//! The run on Hypervisor.framework: one VM, one vCPU, one region of memory.

use std::ffi::c_void;
use std::time::Instant;

use crate::{
    Answer, BASE, Error, SENTRY, SENTRY_BASE, SENTRY_STACK, SIZE, TABLES, USER_STACK, answer,
    build_tables, load_elf, load_sentry, start_offset,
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
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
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
/// T0SZ 25 (39-bit), walks cached write-back, inner shareable, 4 KiB granule, no TTBR1 walks,
/// 36-bit physical addresses.
const TCR: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (1 << 32);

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

struct Region(*mut u8);

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: the region was mapped with this size and is no longer used by the VM.
        unsafe { munmap(self.0.cast(), SIZE) };
    }
}

/// Runs the embedded program under the embedded sentry, until it calls `exit_group`.
pub fn run() -> Result<Run, Error> {
    let t0 = Instant::now();
    // SAFETY: an anonymous private mapping; checked below.
    let ptr = unsafe {
        mmap(
            std::ptr::null_mut(),
            SIZE,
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
    let region = Region(ptr.cast());
    // SAFETY: the mapping is SIZE bytes, readable and writable, and only this function uses it.
    let mem = unsafe { std::slice::from_raw_parts_mut(region.0, SIZE) };
    load_sentry(SENTRY, mem)?;
    let start = SENTRY_BASE + start_offset(SENTRY).ok_or(Error::SentryTooLarge)?;
    build_tables(mem);
    let entry = load_elf(crate::PROGRAM, mem)?;

    // SAFETY: the calls follow Hypervisor.framework's contract: one VM per process, a vCPU used
    // only on this thread, memory mapped for the VM's whole life.
    unsafe {
        hv("hv_vm_create", hv_vm_create(std::ptr::null_mut()))?;
        let result = (|| {
            hv(
                "hv_vm_map",
                hv_vm_map(region.0.cast(), BASE, SIZE, HV_MEMORY_RWX),
            )?;
            let mut vcpu = 0u64;
            let mut exit: *const ExitInfo = std::ptr::null();
            hv(
                "hv_vcpu_create",
                hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            )?;
            let r = drive(vcpu, exit, mem, start, entry, t0);
            hv_vcpu_destroy(vcpu);
            r
        })();
        hv_vm_destroy();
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
) -> Result<Run, Error> {
    unsafe {
        let mmfr0 = get_sys(vcpu, ID_AA64MMFR0_EL1);
        let granule_4k = (mmfr0 >> 28) & 0xf != 0xf;
        sys(vcpu, MAIR_EL1, 0xff)?;
        sys(vcpu, TCR_EL1, TCR)?;
        sys(vcpu, TTBR0_EL1, TABLES)?;
        sys(vcpu, VBAR_EL1, SENTRY_BASE)?;
        sys(vcpu, CPACR_EL1, 3 << 20)?;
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
