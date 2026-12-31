//! The platform on Hypervisor.framework: one VM per process, kept for the platform's life, and
//! one world per run. A run maps the sentry and the program in a fresh region, maps the image
//! read-only from its file, and steps the vCPU until the program ends.

use crate::waits::{Cause, Report, Trace};
use std::arch::asm;
use std::ffi::c_void;
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use std::path::{Path, PathBuf};

use poet_vm::boundary;
use poet_vm::{
    Cancel, Checked, Count, Counts, Error, Outcome, Platform, ReadSummary, Snapshot, World,
};
use poet_vm_image::layer::Capacity;
use poet_vm_layer::{ExtentFile, LayerFile, MappedImage, Pages};
use poet_vm_linux::caps::{Caps, IdRegisters};
use poet_vm_linux::{LayerZone, counts, nr};

use crate::batch::{Span, TouchedBatch};
use crate::crew::{Crew, Parked, SleepEnd, WaitEnd};
use crate::elf;
use crate::layout::{
    self, CONTROL, DIRTY, HOST_PAGE, IMAGE_BASE, LAYER_BASE, POOL_BASE, POOL_MAX, PROGRAM,
    PROGRAM_LOW, READ_ONLY, REGION_BASE, REGION_SIZE, RESULT, SEGMENTS_TABLE, SENTRY_BASE,
    SENTRY_STACK_TOP, SENTRY_START, SPARSE, STACK_END, TABLES, Tables, WORLD_CPUS,
};
use crate::snapshot::{self, State, Worker};
use crate::spares::Spares;

/// The sentry, a flat binary built by `build.rs`.
const SENTRY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/sentry.bin"));

/// The SHA-256 of the sentry: what a snapshot records of the build that made it, so a clone
/// refuses one another sentry made, whose code and data it would run.
fn sentry_digest() -> [u8; 32] {
    use sha2::{Digest, Sha256};
    static DIGEST: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    *DIGEST.get_or_init(|| Sha256::digest(SENTRY).into())
}
/// The magic the sentry checks in the control block, and the layout the sentry reads.
const MAGIC_CONTROL: u64 = 0x424a_4354_524c_0001;
const MAGIC_RESULT: u64 = 0x424a_5245_5355_4c54;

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
    fn hv_vm_unmap(ipa: u64, size: usize) -> i32;
    fn hv_vcpu_create(vcpu: *mut u64, exit: *mut *const ExitInfo, config: *mut c_void) -> i32;
    fn hv_vcpu_destroy(vcpu: u64) -> i32;
    fn hv_vcpu_run(vcpu: u64) -> i32;
    fn hv_vcpu_set_pending_interrupt(vcpu: u64, kind: u32, pending: bool) -> i32;
    fn hv_vcpus_exit(vcpus: *const u64, count: u32) -> i32;
    fn hv_vcpu_get_reg(vcpu: u64, reg: u32, value: *mut u64) -> i32;
    fn hv_vcpu_set_reg(vcpu: u64, reg: u32, value: u64) -> i32;
    fn hv_vcpu_get_sys_reg(vcpu: u64, reg: u16, value: *mut u64) -> i32;
    fn hv_vcpu_set_sys_reg(vcpu: u64, reg: u16, value: u64) -> i32;
    fn hv_vcpu_get_simd_fp_reg(vcpu: u64, reg: u32, value: *mut [u8; 16]) -> i32;
    // Takes its value in v0, which Rust cannot pass to a foreign function yet; called by
    // `set_simd`, and declared without its arguments.
    fn hv_vcpu_set_simd_fp_reg();
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn madvise(addr: *mut c_void, len: usize, advice: i32) -> i32;
    fn mincore(addr: *const c_void, len: usize, vec: *mut u8) -> i32;
    fn getentropy(buf: *mut c_void, len: usize) -> i32;
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
    fn sysctlbyname(
        name: *const u8,
        old: *mut c_void,
        oldlen: *mut usize,
        new: *mut c_void,
        newlen: usize,
    ) -> i32;
}

// Mach, for the remap after a boundary call.
unsafe extern "C" {
    fn mach_absolute_time() -> u64;
    fn mach_vm_remap(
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
    static mach_task_self_: u32;
}

/// `VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE`: replace the range in place.
const VM_FLAGS_FIXED_OVERWRITE: i32 = 0x4000;
/// `VM_INHERIT_SHARE`: a child process would share these pages, as it does for the mapping.
const VM_INHERIT_SHARE: u32 = 0;

/// The host pages that cover `[at, at + len)` inside a region of `region_len` bytes, as a range of
/// offsets: rounded out to the host's page size, and never past the region.
/// `None` when the range is empty.
fn touched_pages(at: usize, len: usize, region_len: usize) -> Option<(usize, usize)> {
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
const MADV_FREE_REUSABLE: i32 = 7;
/// The warm reserve of a world: free memory kept mapped up to this, given back above it (the owner's
/// choice of 2026-12-10).
pub const WARM_RESERVE: u64 = 64 << 20;
const BLOCK: u64 = 2 << 20;

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const MAP_PRIVATE: i32 = 2;
const MAP_FIXED: i32 = 0x10;

/// What a world's layer can hold: rows, path bytes, extents and data pages. A constant
/// of the adapter: what is not used costs nothing but the tables carboy clears when it makes the
/// layer. A folder moved in the layer takes a new row for each entry under it, so the rows hold a
/// toolchain's tree twice, as its installer unpacks it and moves it into place. The data pages
/// (4 GiB) are no table: a page costs nothing until the world writes it.
pub const LAYER_CAPACITY: Capacity = Capacity {
    entries: 1 << 17,
    path_bytes: 4 << 20,
    extents: 1 << 16,
    data_pages: 1 << 18,
};
/// The data pages of 16 KiB a layer keeps in memory before a write asks for a spill: 64 MiB.
pub const LAYER_BUDGET: u32 = 4096;
const MAP_ANON: i32 = 0x1000;
const HV_MEMORY_READ: u64 = 1 << 0;
/// Instruction fetch: the program runs code from the image's pages.
const HV_MEMORY_EXEC: u64 = 1 << 2;
const HV_MEMORY_RWX: u64 = 0b111;
const EXIT_EXCEPTION: u32 = 1;
/// The run was stopped by `hv_vcpus_exit`.
const EXIT_CANCELED: u32 = 0;
const EC_HVC64: u64 = 0x16;
const MDSCR_EL1: u16 = 0x8012;
const EC_SHIFT: u32 = 26;

const X0: u32 = 0;
const X30: u32 = 30;
const PC: u32 = 31;
const FPCR: u32 = 32;
const FPSR: u32 = 33;
const CPSR: u32 = 34;

const SCTLR_EL1: u16 = 0xc080;
const CPACR_EL1: u16 = 0xc082;
const TTBR0_EL1: u16 = 0xc100;
const TCR_EL1: u16 = 0xc102;
const SPSR_EL1: u16 = 0xc200;
const ELR_EL1: u16 = 0xc201;
const SP_EL0: u16 = 0xc208;

const FAR_EL1: u16 = 0xc300;
const ESR_EL1: u16 = 0xc290;
const MAIR_EL1: u16 = 0xc510;
const VBAR_EL1: u16 = 0xc600;
const CNTKCTL_EL1: u16 = 0xc708;
const SP_EL1: u16 = 0xe208;
const TPIDR_EL1: u16 = 0xc684;
const TPIDR_EL0: u16 = 0xde82;
/// Where the sentry copies the frame of a thread's `clone`, 256 bytes a slot.
const CLONE_FRAMES: u64 = 0x4010_2000;
/// The CPUs the program is told of.
const CONTROL_CPUS: u64 = CONTROL + 120;
/// How often the world's first thread stops the vCPUs still running once the world has ended.
const STOP_EVERY: std::time::Duration = std::time::Duration::from_millis(1);
const EAGAIN: i64 = 11;
const EINTR: i64 = 4;
const EFAULT: i64 = 14;
const EINVAL: i64 = 22;
const ETIMEDOUT: i64 = 110;

const ID_AA64MMFR1_EL1: u16 = 0xc039;
const ID_AA64PFR0_EL1: u16 = 0xc020;
const ID_AA64ISAR0_EL1: u16 = 0xc030;
const ID_AA64ISAR1_EL1: u16 = 0xc031;
/// `AT_HWCAP` and `AT_HWCAP2` for the sentry's `execve`, after the CPUs.
const CONTROL_CAPS: u64 = CONTROL + 128;
/// The host's wall clock at the run's start, in nanoseconds since the Unix epoch.
const CONTROL_EPOCH: u64 = CONTROL + 56;
/// 1 in a deterministic world, then the memory it is told of, in bytes (ADR h5d2).
const CONTROL_DETERMINISTIC: u64 = CONTROL + 144;
/// 1 when the world has a boundary port of its caller's (ADR nz4h).
const CONTROL_BOUNDARY: u64 = CONTROL + 168;
/// The standard streams the caller gave as links, a bit each for descriptors 0 to 2, in the next
/// byte those of them that are sockets (ADR hf8d), and in the third those that are terminals
/// (ADR hku3).
const CONTROL_STREAMS: u64 = CONTROL + 176;
/// The first program's working folder: the address of its path in the stack's top block and its
/// length, or zeroes for the root (ADR hf8d).
const CONTROL_DIR: u64 = CONTROL + 184;
/// The signals the caller sends from outside the world, a bit each, which the host sets and the
/// sentry takes (ADR hku3).
const CONTROL_OUTSIDE: u64 = CONTROL + 200;
/// 1 once the sentry found no block left for the world (ADR 2qux).
const CONTROL_MEMORY_OUT: u64 = CONTROL + 208;
/// The image's own length, where its base starts in the image's range, and the base's length:
/// zeroes but the first for an image with no base (ADR kpw8).
const CONTROL_BASE: u64 = CONTROL + 216;
/// The number of the image's shared images, whose places in the image's range are at
/// `layout::SHARED_TABLE` (ADR kpw8).
const CONTROL_SHARED: u64 = CONTROL + 240;
// Final control word, immediately before RESULT. Set only for a new compact layer.
const CONTROL_COMPACT: u64 = CONTROL + 248;
/// The wall clock's start in a deterministic world: 2000-01-01T00:00:00Z.
const DET_EPOCH_NS: u64 = 946_684_800 * 1_000_000_000;
/// The CPUs a deterministic world is told of: its threads run one at a time.
const DET_CPUS: u64 = 1;
/// The memory a deterministic world is told of.
const DET_RAM: u64 = 4 << 30;
/// The processor features a deterministic world is told of: the floating point and Advanced
/// SIMD every aarch64 processor has (`HWCAP_FP`, `HWCAP_ASIMD`).
const DET_CAPS: Caps = Caps {
    hwcap: 0b11,
    hwcap2: 0,
};

/// What ends a run from outside and decides its crossings: the world's cancel and boundary port.
#[derive(Clone, Copy)]
struct Ends<'a> {
    cancel: Option<&'a Cancel>,
    boundary: &'a boundary::Port,
    /// The standard streams the caller gave (ADR hf8d).
    streams: Option<&'a poet_vm::Streams>,
    /// What sends signals into the world from outside (ADR hku3).
    signals: Option<&'a poet_vm::Signaller>,
}

impl<'a> Ends<'a> {
    fn of(world: &'a World) -> Ends<'a> {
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
struct Mode {
    turn_time: u64,
    clone_probe: Option<fn(&'static str)>,
    ring: bool,
    seed: Option<u64>,
}

impl Mode {
    /// The mode of `world` on a platform whose ring is `ring`: a deterministic world has none.
    fn of(world: &World, ring: bool) -> Mode {
        Mode {
            turn_time: 0,
            clone_probe: None,
            ring: ring && world.deterministic.is_none(),
            seed: world.deterministic,
        }
    }

    /// The processor features the program is told of: the machine's, or the fixed ones.
    fn caps(self, machine: Caps) -> Caps {
        if self.seed.is_some() {
            DET_CAPS
        } else {
            machine
        }
    }

    /// Whether the program may read the counter itself.
    fn counter_el0(self) -> bool {
        self.seed.is_none()
    }
}

/// The random bytes of a deterministic world: SplitMix64 from its seed. Not secret.
struct Seeded(u64);

impl Seeded {
    fn new(seed: u64) -> Seeded {
        Seeded(seed)
    }

    fn fill(&mut self, out: &mut [u8]) {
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
/// T0SZ 25 (39-bit), walks cached write-back, inner shareable, 4 KiB granule, no TTBR1 walks,
/// 36-bit physical addresses.
const TCR: u64 = 25 | (1 << 8) | (1 << 10) | (3 << 12) | (1 << 23) | (1 << 32);
/// Fills `buf` with random bytes from the system, with `getentropy`, 256 bytes a call: opening
/// `/dev/urandom` cost about 34 us of a world's start.
fn getrandom(buf: &mut [u8]) -> Result<(), Error> {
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

fn hv(call: &'static str, code: i32) -> Result<(), Error> {
    if code == 0 {
        Ok(())
    } else {
        Err(Error::Hypervisor { call, code })
    }
}

/// A host mapping, unmapped when dropped.
struct Mapping {
    ptr: *mut u8,
    len: usize,
}

// SAFETY: a mapping is owned by one value. It moves to the clearing thread only after a world has
// ended, and it comes back before the next world runs; no vCPU reads or
// writes it while it is away.
unsafe impl Send for Mapping {}

impl Mapping {
    fn anonymous(len: usize) -> Result<Mapping, Error> {
        // SAFETY: an anonymous private mapping; checked below.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(Error::Host { call: "mmap" });
        }
        Ok(Mapping {
            ptr: ptr.cast(),
            len,
        })
    }

    fn file(file: &File, len: usize) -> Result<Mapping, Error> {
        // SAFETY: a private read-only mapping of the file; checked below. The length is rounded to
        // the host page, so the mapping covers the whole image.
        let ptr = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if ptr as isize == -1 {
            return Err(Error::Host { call: "mmap" });
        }
        Ok(Mapping {
            ptr: ptr.cast(),
            len,
        })
    }

    /// Two files mapped one after the other, read-only, as one mapping: `first` for `first_len`
    /// bytes, then `second` for `second_len`, each a whole number of host pages (ADR kpw8).
    /// Maps `parts`, each a file and the length it takes, one after the other in one range.
    fn files(parts: &[(&File, usize)]) -> Result<Mapping, Error> {
        // The range is reserved first, so the files land next to each other.
        let whole = Mapping::anonymous(parts.iter().map(|p| p.1).sum())?;
        let mut at = 0;
        for &(file, len) in parts {
            // SAFETY: a private read-only mapping of the file over part of the range reserved
            // above, which this function owns; checked below.
            let ptr = unsafe {
                mmap(
                    whole.ptr.add(at).cast(),
                    len,
                    PROT_READ,
                    MAP_PRIVATE | MAP_FIXED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr as isize == -1 {
                return Err(Error::Host { call: "mmap" });
            }
            at += len;
        }
        Ok(whole)
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the mapping is `len` bytes, owned by this value, and not aliased.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping is `len` bytes, owned by this value.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping was made with this length, and the VM no longer maps it.
        unsafe { munmap(self.ptr.cast(), self.len) };
    }
}

/// A world's memory: the sentry's block at `REGION_BASE` and the pool at `POOL_BASE`,
/// both mapped in the VM for the platform's life.
struct Region {
    block: Mapping,
    pool: Mapping,
    /// The ranges a clone maps privately from its snapshot's file, by guest address and length:
    /// the clear replaces them with fresh memory instead of zeroing them.
    from_file: Vec<(u64, u64)>,
    /// Only a complete, pristine set of private mappings has a key.
    prepared: Option<Checked>,
}

impl Region {
    /// Maps a new region in the VM, with a pool of `pool_len` bytes.
    fn new(pool_len: u64) -> Result<Region, Error> {
        let block = Mapping::anonymous(REGION_SIZE as usize)?;
        let pool = Mapping::anonymous(pool_len as usize)?;
        // SAFETY: both are mapped at their addresses until `unmap`, and dropped only after it.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(block.ptr.cast(), REGION_BASE, block.len, HV_MEMORY_RWX),
            )?;
            if let Err(e) = hv(
                "hv_vm_map",
                hv_vm_map(pool.ptr.cast(), POOL_BASE, pool.len, HV_MEMORY_RWX),
            ) {
                hv_vm_unmap(REGION_BASE, block.len);
                return Err(e);
            }
        }
        Ok(Region {
            block,
            pool,
            from_file: Vec::new(),
            prepared: None,
        })
    }

    /// Whether the guest address `ipa` lies in a range mapped from a snapshot.
    fn in_file(&self, ipa: u64) -> bool {
        self.from_file
            .iter()
            .any(|&(at, len)| (at..at + len).contains(&ipa))
    }

    /// The host's mapping of the guest address `ipa`, in the sentry's block or the pool, for `len`
    /// bytes; `None` outside them.
    fn host(&self, ipa: u64, len: u64) -> Option<*mut u8> {
        let inside = |base: u64, m: &Mapping| {
            (ipa >= base && ipa.checked_add(len)? <= base + m.len as u64)
                // SAFETY: the offset lies inside the mapping, checked just above.
                .then(|| unsafe { m.ptr.add((ipa - base) as usize) })
        };
        inside(REGION_BASE, &self.block).or_else(|| inside(POOL_BASE, &self.pool))
    }

    /// Maps `len` bytes of `file` at `offset` privately over the guest range at `ipa`: the range
    /// leaves the VM, the host's memory under it is replaced, and it comes back (ADR jup3's rule
    /// for host memory the VM maps). The clone is charged only the pages it writes.
    fn map_from_file(&mut self, file: &File, ipa: u64, len: u64, offset: u64) -> Result<(), Error> {
        let at = self.host(ipa, len).ok_or(Error::Host {
            call: "a snapshot range outside the region",
        })?;
        // SAFETY: the range lies in this region's mappings; it leaves the VM before its host
        // memory is replaced, and comes back after. No vCPU runs.
        unsafe {
            hv("hv_vm_unmap", hv_vm_unmap(ipa, len as usize))?;
            let mapped = mmap(
                at.cast(),
                len as usize,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_FIXED,
                file.as_raw_fd(),
                offset as i64,
            );
            self.from_file.push((ipa, len));
            if mapped as isize == -1 || mapped.cast::<u8>() != at {
                return Err(Error::Host { call: "mmap" });
            }
            hv(
                "hv_vm_map",
                hv_vm_map(at.cast(), ipa, len as usize, HV_MEMORY_RWX),
            )
        }
    }

    /// Replaces every range mapped from a snapshot with fresh anonymous memory, which reads as
    /// zero: what a clone wrote goes with it, and the file is no longer mapped.
    fn unmap_files(&mut self) -> Result<(), Error> {
        for (ipa, len) in std::mem::take(&mut self.from_file) {
            let at = self.host(ipa, len).ok_or(Error::Host {
                call: "a snapshot range outside the region",
            })?;
            // SAFETY: as in `map_from_file`; no vCPU runs during a clear.
            unsafe {
                hv_vm_unmap(ipa, len as usize);
                let mapped = mmap(
                    at.cast(),
                    len as usize,
                    PROT_READ | PROT_WRITE,
                    MAP_PRIVATE | MAP_ANON | MAP_FIXED,
                    -1,
                    0,
                );
                if mapped as isize == -1 || mapped.cast::<u8>() != at {
                    return Err(Error::Host { call: "mmap" });
                }
                hv(
                    "hv_vm_map",
                    hv_vm_map(at.cast(), ipa, len as usize, HV_MEMORY_RWX),
                )?;
            }
        }
        Ok(())
    }

    /// The pool's blocks.
    fn pool_blocks(&self) -> u64 {
        self.pool.len as u64 / BLOCK
    }
}

/// Takes a region out of the VM. An unmapped range is refused by the framework; that is ignored.
fn unmap_region(pool_len: usize) {
    // SAFETY: nothing runs; the ranges are the region's addresses.
    unsafe {
        hv_vm_unmap(REGION_BASE, REGION_SIZE as usize);
        hv_vm_unmap(POOL_BASE, pool_len);
    }
}

/// The pool a world may use: the machine's memory, up to `POOL_MAX`, in whole blocks.
/// Only the blocks a program touches cost memory, so this is a limit and not a reservation.
fn pool_len() -> u64 {
    let mut bytes = 0u64;
    let mut len = std::mem::size_of::<u64>();
    // SAFETY: the name is NUL-terminated, and `bytes` holds the 8 bytes `hw.memsize` gives.
    let ok = unsafe {
        sysctlbyname(
            c"hw.memsize".as_ptr().cast(),
            (&mut bytes as *mut u64).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } == 0;
    let bytes = if ok && bytes > 0 { bytes } else { 8 << 30 };
    bytes.min(POOL_MAX) / BLOCK * BLOCK
}

/// The pool blocks the dirty set in the sentry's block names, in order.
fn dirty_blocks(block: &[u8], pool_blocks: u64) -> Vec<u64> {
    let at = (DIRTY - REGION_BASE) as usize;
    let mut out = Vec::new();
    for w in 0..pool_blocks.div_ceil(64) {
        let i = at + w as usize * 8;
        let mut bits = u64::from_le_bytes(
            block[i..i + 8]
                .try_into()
                .expect("an 8-byte slice is a [u8; 8]"),
        );
        while bits != 0 {
            let b = w * 64 + u64::from(bits.trailing_zeros());
            if b < pool_blocks {
                out.push(b);
            }
            bits &= bits - 1;
        }
    }
    out
}

/// Zeroes what a world used, and gives those pages back to the host.
/// The pool blocks the dirty set names are zeroed, then the whole sentry's block, which
/// holds the dirty set: a pool block the world never used is still zero, as no table mapped it.
/// The pages are released only after that, so whatever the host keeps or refills on the next
/// touch is zero too.
fn clear(mut region: Region) -> Result<Region, Error> {
    let blocks = dirty_blocks(region.block.bytes(), region.pool_blocks());
    // At most 16 MiB dirty. A short program can touch only a few pages of each block.
    let small = blocks.len() <= 8;
    for b in blocks {
        // A block a clone mapped from its snapshot is replaced whole below, never written.
        if region.in_file(POOL_BASE + b * BLOCK) {
            continue;
        }
        let at = (b * BLOCK) as usize;
        let block = &mut region.pool.bytes_mut()[at..at + BLOCK as usize];
        // For a large build only check residency on the sentry's sparse blocks.
        if small || is_sparse(region.block.bytes(), b) {
            zero_held(block)?;
        } else {
            block.fill(0);
        }
        // SAFETY: the block lies in the pool mapping, which the VM does not run against now.
        if unsafe {
            madvise(
                region.pool.ptr.add(at).cast(),
                BLOCK as usize,
                MADV_FREE_REUSABLE,
            )
        } != 0
        {
            return Err(Error::Host { call: "madvise" });
        }
    }
    if !region.in_file(REGION_BASE) {
        zero_held(region.block.bytes_mut())?;
        // SAFETY: the range is this mapping, which the VM does not run against now.
        if unsafe {
            madvise(
                region.block.ptr.cast(),
                region.block.len,
                MADV_FREE_REUSABLE,
            )
        } != 0
        {
            return Err(Error::Host { call: "madvise" });
        }
    }
    region.unmap_files()?;
    Ok(region)
}

/// Whether the sparse set in the sentry's block `block` names pool block `b`.
fn is_sparse(block: &[u8], b: u64) -> bool {
    let i = (SPARSE - REGION_BASE) as usize + (b / 64) as usize * 8;
    block.get(i..i + 8).is_some_and(|w| {
        u64::from_le_bytes(w.try_into().expect("an 8-byte slice is a [u8; 8]")) & 1 << (b % 64) != 0
    })
}

/// `mincore`'s marks of a page that may hold bytes: in memory, or paged out to the compressor.
const MINCORE_HELD: u8 = 0x1 | 0x20;

/// Zeroes the host pages of `bytes`, an anonymous mapping, that may hold bytes: those `mincore`
/// marks in memory or paged out. Any other page of an anonymous mapping is the zero
/// page at its next touch, so writing it would only fault it in. `mincore` costs about as much as
/// writing a block that is all in memory, so this is for blocks mostly untouched. `bytes` starts on
/// a host page.
fn zero_held(bytes: &mut [u8]) -> Result<(), Error> {
    const CHUNK: usize = 128;
    let page = HOST_PAGE as usize;
    let mut marks = [0u8; CHUNK];
    for chunk in bytes.chunks_mut(CHUNK * page) {
        // SAFETY: the chunk is mapped and `marks` holds a byte for each of its pages.
        if unsafe { mincore(chunk.as_ptr().cast(), chunk.len(), marks.as_mut_ptr()) } != 0 {
            return Err(Error::Host { call: "mincore" });
        }
        for (bytes, mark) in chunk.chunks_mut(page).zip(marks) {
            if mark & MINCORE_HELD != 0 {
                bytes.fill(0);
            }
        }
    }
    Ok(())
}

/// Waits for a clearing thread. A thread that failed leaves the region's pages in the VM with no
/// host mapping under them, so the caller unmaps them from the VM before it sees the error.
fn finish_clear<T>(handle: JoinHandle<Result<T, Error>>) -> Result<T, Error> {
    handle.join().map_err(|_| Error::Host { call: "clear" })?
}

fn round_up(n: u64, to: u64) -> u64 {
    n.div_ceil(to) * to
}

/// The poet-vm platform on Hypervisor.framework. One per process: the framework allows one VM.
pub struct HvfPlatform {
    vcpu: u64,
    exit: *const ExitInfo,
    /// SCTLR_EL1 for every world, chosen once from the features the vCPU reports.
    sctlr: u64,
    /// The processor features every world tells its programs of, from the vCPU's ID registers.
    caps: Caps,
    /// The free memory a world keeps mapped, in bytes (see [`WARM_RESERVE`]).
    warm_reserve: u64,
    compact_build: bool,
    scoped_read: Option<Vec<u8>>,
    journal: Option<Mutex<crate::journal::Journal>>,
    /// The images this platform has checked, by identity. A world whose
    /// image is listed here maps it without checking it again.
    checked: Vec<ImagesKey>,
    /// The image the VM maps now, kept while the next world uses the same one.
    image: Option<KeptImage>,
    /// The snapshots this platform has checked by their digest or written, by identity: a clone
    /// of one listed here opens it by its layout alone.
    snapshots: Vec<Checked>,
    /// The region the VM maps at `REGION_BASE` and `POOL_BASE`, zeroed and kept between worlds
    /// `None` while a world runs or after a clear failed, and
    /// the next world maps a new one.
    region: Option<Region>,
    /// The size of a world's pool.
    pool_len: u64,
    /// Whether a boundary call remaps the pages it read. On by default; a measurement
    /// turns it off as its control.
    remap: bool,
    /// The ring for the sentry's writes to descriptors 1 and 2. Off by default.
    ring: bool,
    /// What the last world's responder did, if the ring was on.
    last_ring: Option<crate::ring::Stats>,
    waits: Option<Trace>,
    /// Called with the process's footprint at each step of a boundary write: `before-read`,
    /// `read` (after the copy, before the remap) and `remapped`. A measurement's probe.
    probe: Option<fn(&'static str, u64)>,
    clone_probe: Option<fn(&'static str)>,
    prepare_clones: bool,
    quantum: Option<std::num::NonZeroU32>,
    /// The interval of the sampler, when a profile is asked for.
    sample_every: Option<std::time::Duration>,
    sample_callers: Option<std::ops::Range<u64>>,
    /// What the last world's sampler saw.
    last_profile: Option<crate::sample::Profile>,
    /// The thread that is zeroing the last world's region. The next world waits for it.
    clearing: Option<JoinHandle<Result<Region, Error>>>,
    /// The kept vCPUs that run the threads a program starts, across worlds. Dropped
    /// before the VM, which cannot be destroyed while a vCPU exists.
    spares: Option<Spares<Vcpu>>,
}

/// A vCPU kept with the host thread that made it.
struct Vcpu {
    id: u64,
    exit: *const ExitInfo,
}

impl Vcpu {
    /// Makes a vCPU on this thread.
    fn make() -> Option<Vcpu> {
        let mut id = 0u64;
        let mut exit: *const ExitInfo = std::ptr::null();
        // SAFETY: the vCPU is made on this thread, and only this thread runs or destroys it.
        (unsafe { hv_vcpu_create(&mut id, &mut exit, std::ptr::null_mut()) } == 0)
            .then_some(Vcpu { id, exit })
    }

    /// Destroys the vCPU, on the thread that made it.
    fn unmake(self) {
        // SAFETY: made by `make` on this thread, and no run is in progress.
        unsafe { hv_vcpu_destroy(self.id) };
    }
}

/// The threads a world's vCPUs run besides the platform's own: at most every thread slot but 0.
const SPARES: usize = poet_vm_linux::MAX_THREADS - 1;

/// The identity of an image, its base and its shared images, for a check that passed.
type ImagesKey = (ImageKey, Option<ImageKey>, Vec<ImageKey>);

/// An image mapped in the VM, with the identity it was checked under.
struct KeptImage {
    key: ImagesKey,
    mapping: Mapping,
    /// The image's own length, and where its base lies in the mapping and its length (ADR kpw8).
    image_len: u64,
    base: Option<(u64, u64)>,
    /// Where each shared image lies in the mapping, and its length, in the image's order.
    shared: Vec<(u64, u64)>,
}

impl KeptImage {
    /// The image as carboy reads it, over its base and with its shared images when it has them.
    fn image(&self) -> Result<poet_vm_image::Image<'_>, poet_vm_image::Error> {
        let bytes = self.mapping.bytes();
        let part = |(at, len): (u64, u64)| {
            poet_vm_image::Image::open_tables(&bytes[at as usize..(at + len) as usize])
        };
        let base = self.base.map(part).transpose()?;
        let shared = self
            .shared
            .iter()
            .map(|&p| part(p))
            .collect::<Result<Vec<_>, _>>()?;
        poet_vm_image::Image::open_with(&bytes[..self.image_len as usize], base.as_ref(), &shared)
    }

    /// What the sentry is told of the image's base: the image's own length, then where its base
    /// starts in the image's range and its length; zeroes but the first for an image with none.
    fn base_words(&self) -> [u64; 3] {
        let (at, len) = self.base.unwrap_or((0, 0));
        [self.image_len, at, len]
    }
}

/// An image file open for a check: the file, its identity and its length.
type OpenImage = (File, ImageKey, u64);

/// An image checked for a world, open, with its base and its shared images when it has them
/// (ADR kpw8).
struct CheckedImage {
    file: File,
    key: ImageKey,
    len: u64,
    base: Option<OpenImage>,
    shared: Vec<OpenImage>,
}

impl CheckedImage {
    /// Where the base starts in the guest's image range: after the image, on a host page.
    fn base_at(&self) -> u64 {
        round_up(self.len, HOST_PAGE)
    }

    /// Where each shared image starts in the image's range, and its length: after the base, or
    /// the image, each on a host page.
    fn shared_places(&self) -> Vec<(u64, u64)> {
        let mut at = match &self.base {
            None => self.base_at(),
            Some((_, _, len)) => round_up(self.base_at() + len, HOST_PAGE),
        };
        self.shared
            .iter()
            .map(|(_, _, len)| {
                let place = (at, *len);
                at = round_up(at + len, HOST_PAGE);
                place
            })
            .collect()
    }

    /// The bytes the guest sees at the image's address.
    fn span(&self) -> u64 {
        if let Some(&(at, len)) = self.shared_places().last() {
            return at + len;
        }
        match &self.base {
            None => self.len,
            Some((_, _, len)) => self.base_at() + len,
        }
    }

    /// The identity of the image, its base and its shared images.
    fn key(&self) -> ImagesKey {
        (
            self.key,
            self.base.as_ref().map(|b| b.1),
            self.shared.iter().map(|s| s.1).collect(),
        )
    }
}

/// What identifies an image file for a check that passed: its device, inode, size, and its
/// modification and change times. Images are renamed into place and never written in place, so a
/// new image has a new inode; a write or a `chmod` changes a change time the kernel sets itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct ImageKey {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

impl ImageKey {
    fn of(meta: &std::fs::Metadata) -> ImageKey {
        use std::os::unix::fs::MetadataExt;
        ImageKey {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.len(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
            ctime: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// The key as a [`Checked`], whose words are, in order: the device, the inode, the length, the
    /// modification time's seconds and nanoseconds, and the change time's seconds and nanoseconds.
    fn checked(&self) -> Checked {
        Checked::from_words([
            self.dev,
            self.ino,
            self.len,
            self.mtime.0 as u64,
            self.mtime.1 as u64,
            self.ctime.0 as u64,
            self.ctime.1 as u64,
        ])
    }
}

/// The most images a platform keeps checked. A platform given more starts again from none, so
/// its memory is bounded however many images it sees.
const CHECKED_LIMIT: usize = 16;

impl HvfPlatform {
    /// The processor features every world of this platform tells its programs of, in their
    /// `AT_HWCAP` and `AT_HWCAP2` and in `/proc/cpuinfo`: those of the vCPU that a program uses
    /// with no help from the kernel.
    pub fn caps(&self) -> Caps {
        self.caps
    }

    /// Creates the process's VM and its vCPU. Fails if another platform already holds the VM.
    pub fn new() -> Result<HvfPlatform, Error> {
        // SAFETY: the calls follow Hypervisor.framework's contract: one VM per process, and the
        // vCPU is used only on this thread, through this value.
        unsafe {
            hv("hv_vm_create", hv_vm_create(std::ptr::null_mut()))?;
            let mut vcpu = 0u64;
            let mut exit: *const ExitInfo = std::ptr::null();
            if let Err(e) = hv(
                "hv_vcpu_create",
                hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            ) {
                hv_vm_destroy();
                return Err(e);
            }
            let sctlr = layout::sctlr(get_sys(vcpu, ID_AA64MMFR1_EL1));
            let caps = Caps::from_ids(&IdRegisters {
                pfr0: get_sys(vcpu, ID_AA64PFR0_EL1),
                isar0: get_sys(vcpu, ID_AA64ISAR0_EL1),
                isar1: get_sys(vcpu, ID_AA64ISAR1_EL1),
            });
            Ok(HvfPlatform {
                vcpu,
                exit,
                sctlr,
                caps,
                warm_reserve: WARM_RESERVE,
                compact_build: false,
                scoped_read: None,
                journal: None,
                checked: Vec::new(),
                image: None,
                snapshots: Vec::new(),
                region: None,
                pool_len: pool_len(),
                remap: true,
                ring: false,
                last_ring: None,
                probe: None,
                clone_probe: None,
                prepare_clones: false,
                waits: None,
                sample_every: None,
                sample_callers: None,
                quantum: None,
                last_profile: None,
                clearing: None,
                spares: Some(Spares::new(SPARES, Vcpu::make, Vcpu::unmake)),
            })
        }
    }
}

impl Drop for HvfPlatform {
    fn drop(&mut self) {
        // The kept vCPUs are destroyed first, each on its own thread.
        drop(self.spares.take());
        // A clear that is still running finishes first; its region is then unmapped from the VM
        // and dropped, before the VM is destroyed.
        let _ = self.wait_clear();
        if let Some(region) = self.region.take() {
            unmap_region(region.pool.len);
            drop(region);
        }
        // SAFETY: the vCPU and the VM were created by `new`, and no run is in progress.
        unsafe {
            hv_vcpu_destroy(self.vcpu);
            hv_vm_destroy();
        }
    }
}

impl HvfPlatform {
    /// Record a fresh single-threaded read-only run with a caller-provided
    /// boundary. Real calls may have side effects even if recording fails.
    pub fn record_boundary(
        &mut self,
        world: &World,
    ) -> Result<(Outcome, crate::BoundaryLog), Error> {
        if !world.boundary.is_open() || world.deterministic.is_some() {
            return Err(Error::Host {
                call: "recording needs a live boundary",
            });
        }
        let (out, journal) = self.journal_run(world, crate::journal::Journal::default())?;
        Ok((out, journal.finish()?))
    }

    /// Replay socket calls from a private log. No caller port is invoked.
    /// Only the boundary is replayed. Compare the returned status and output
    /// separately when the program also depends on clocks or entropy.
    pub fn replay_boundary(
        &mut self,
        world: &World,
        log: &crate::BoundaryLog,
    ) -> Result<Outcome, Error> {
        let closed = world.clone().boundary(boundary::Closed);
        let (out, journal) = self.journal_run(&closed, log.replay())?;
        journal.finish()?;
        Ok(out)
    }

    fn journal_run(
        &mut self,
        world: &World,
        journal: crate::journal::Journal,
    ) -> Result<(Outcome, crate::journal::Journal), Error> {
        if self.ring
            || world.streams.is_some()
            || world.signals.is_some()
            || world.layer.is_some()
            || world.clone_of.is_some()
        {
            return Err(Error::Host {
                call: "unsupported boundary log scope",
            });
        }
        self.journal = Some(Mutex::new(journal));
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(world)));
        let saved = self.journal.take().expect("installed journal");
        let outcome = run.unwrap_or_else(|p| std::panic::resume_unwind(p))?;
        Ok((outcome, saved.into_inner().expect("the journal lock")))
    }

    /// Run a trusted static executable with one workspace read and captured output.
    /// The caller checks the executable against its launch grant. No time or
    /// randomness isolation is promised. Never retry a refusal unrestricted.
    pub fn read_step(&mut self, world: &World, path: &[u8]) -> Result<Outcome, Error> {
        if world.clone_of.is_some()
            || world.program_at.is_some()
            || world.layer.is_some()
            || world.streams.is_some()
            || world.signals.is_some()
            || world.boundary.is_open()
            || world.dir.is_some()
            || !world.input.is_empty()
            || !world.read_only.is_empty()
            || path.len() > poet_vm_linux::read_only::MAX - 2
            || !path.starts_with(b"/work/")
            || path.contains(&0)
            || path[1..]
                .split(|&b| b == b'/')
                .any(|p| p.is_empty() || p == b"." || p == b"..")
        {
            return Err(Error::Host {
                call: "unsupported read scope",
            });
        }
        self.scoped_read = Some(path.to_vec());
        let result = self.run(world);
        self.scoped_read = None;
        result
    }

    /// Run once with wait attribution. The caller still enforces the limit.
    pub fn observe_run(
        &mut self,
        world: &World,
        operation: u64,
        limit: std::time::Duration,
    ) -> (Result<Outcome, Error>, Report) {
        self.waits = Some(Trace::new());
        let result = self.run(world);
        (
            result,
            self.waits
                .take()
                .expect("active trace")
                .finish(operation, limit),
        )
    }

    /// Observe through snapshot creation, excluding time kept in storage.
    pub fn observe_snapshot(
        &mut self,
        world: &World,
        path: &Path,
        operation: u64,
        limit: std::time::Duration,
    ) -> (Result<Snapshot, Error>, Report) {
        self.waits = Some(Trace::new());
        let result = self.snapshot(world, path);
        (
            result,
            self.waits
                .take()
                .expect("active trace")
                .finish(operation, limit),
        )
    }
}

impl Platform for HvfPlatform {
    fn run(&mut self, world: &World) -> Result<Outcome, Error> {
        poet_vm::preflight(world, poet_vm::Operation::Run)?;
        // The world's threads take its class from this one, which has its own back at the end.
        let _held = crate::qos::hold(world.priority)?;
        if let Some(path) = &world.clone_of {
            return self.run_clone(world, path, || Some(world.input.clone()));
        }
        match self.run_fresh(world, None)? {
            Done::Ended(outcome) => Ok(outcome),
            Done::Kept(_) => Err(Error::Host {
                call: "a snapshot nobody asked for",
            }),
        }
    }

    fn snapshot(&mut self, world: &World, path: &Path) -> Result<Snapshot, Error> {
        poet_vm::preflight(world, poet_vm::Operation::Snapshot { ring: self.ring })?;
        if world.layer.is_some()
            && (self.compact_build || path.exists() || world.layer.as_deref() == Some(path))
        {
            return Err(Error::SnapshotRefused {
                reason: "a layered snapshot needs a fresh path and a standard layer",
            });
        }
        let _held = crate::qos::hold(world.priority)?;
        match self.run_fresh(world, Some(path))? {
            Done::Kept(snapshot) => {
                // This platform wrote the file: its own clones need not read it again.
                self.mark_checked(snapshot.checked);
                Ok(snapshot)
            }
            Done::Ended(outcome) => Err(Error::NotPaused {
                status: outcome.status,
            }),
        }
    }
}

/// How a fresh world ended: its program ended, or it was kept where it waited.
enum Done {
    Ended(Outcome),
    Kept(Snapshot),
}

/// The world's standard input on the host: its bytes, how many were read, and whether a read with
/// none left keeps the world instead of answering its end.
struct Input {
    workers: Vec<Worker>,
    bytes: Vec<u8>,
    at: usize,
    pause: bool,
}

impl HvfPlatform {
    /// Opens the image at `image_path` and checks it, unless this platform checked it unchanged
    /// before: the open file, its identity and its length. With `base_path`, the image is read
    /// over that base, which it must name (ADR kpw8); an image that keeps data in a base and is
    /// given none, or another, is [`Error::ImageBaseMismatch`]. With `shared_paths`, it is read
    /// with those shared images, in its order; images missing, out of order, others or more than it
    /// names are [`Error::ImageSharedMismatch`].
    fn check_image(
        &mut self,
        image_path: &Path,
        base_path: Option<&Path>,
        shared_paths: &[PathBuf],
    ) -> Result<CheckedImage, Error> {
        let unreadable = |path: &Path| Error::ImageUnreadable {
            path: path.to_path_buf(),
        };
        let open = |path: &Path| -> Result<OpenImage, Error> {
            let file = File::open(path).map_err(|_| unreadable(path))?;
            let meta = file.metadata().map_err(|_| unreadable(path))?;
            Ok((file, ImageKey::of(&meta), meta.len()))
        };
        let (file, key, len) = open(image_path)?;
        let base = base_path.map(open).transpose()?;
        let shared = shared_paths
            .iter()
            .map(|p| open(p))
            .collect::<Result<Vec<_>, _>>()?;
        let checked = CheckedImage {
            file,
            key,
            len,
            base,
            shared,
        };
        if checked.span() > layout::IMAGE_MAX {
            return Err(Error::ImageTooLarge {
                len: checked.span(),
            });
        }
        // The host verifies the whole image once, before the first world maps it: a damaged image
        // is refused. A later world maps the same unchanged files without the check.
        let pair = checked.key();
        if !self.checked.contains(&pair) {
            let shared: Vec<&Path> = shared_paths.iter().map(PathBuf::as_path).collect();
            let opened = match (base_path, shared.is_empty()) {
                (None, true) => MappedImage::open(image_path),
                (Some(base), true) => MappedImage::open_on(image_path, base),
                (base, false) => MappedImage::open_with(image_path, base, &shared),
            };
            match opened {
                Ok(_) => {}
                Err(poet_vm_layer::FsError::Image(
                    poet_vm_image::Error::NeedsBase { .. } | poet_vm_image::Error::WrongBase { .. },
                )) => {
                    return Err(Error::ImageBaseMismatch {
                        path: image_path.to_path_buf(),
                    });
                }
                Err(poet_vm_layer::FsError::Image(
                    poet_vm_image::Error::NeedsShared { .. }
                    | poet_vm_image::Error::WrongShared { .. },
                )) => {
                    return Err(Error::ImageSharedMismatch {
                        path: image_path.to_path_buf(),
                    });
                }
                Err(e) => {
                    return Err(Error::ImageDamaged {
                        path: image_path.to_path_buf(),
                        reason: e.to_string(),
                    });
                }
            }
            // The check read the paths, and the mapping uses the open files: they must be the same.
            let same = |path: &Path, key: ImageKey| {
                std::fs::metadata(path).is_ok_and(|m| ImageKey::of(&m) == key)
            };
            if !same(image_path, key)
                || base_path.zip(pair.1).is_some_and(|(p, k)| !same(p, k))
                || shared_paths.iter().zip(&pair.2).any(|(p, k)| !same(p, *k))
            {
                return Err(Error::ImageDamaged {
                    path: image_path.to_path_buf(),
                    reason: "the image was replaced while it was being checked".into(),
                });
            }
            if self.checked.len() == CHECKED_LIMIT {
                self.checked.clear();
            }
            self.checked.push(pair);
        }
        Ok(checked)
    }

    /// Records that the snapshot file `checked` names was checked or written, so a clone of it
    /// unchanged is not checked again.
    fn mark_checked(&mut self, checked: Checked) {
        if self.snapshots.contains(&checked) {
            return;
        }
        if self.snapshots.len() == CHECKED_LIMIT {
            self.snapshots.clear();
        }
        self.snapshots.push(checked);
    }

    /// Opens the snapshot at `path`, checked by its digest unless this platform checked it
    /// unchanged before, or the world's caller says it was checked or written as the file is now
    /// (ADR a9w2), and reads its state.
    fn open_snapshot(
        &mut self,
        path: &Path,
        told: Option<Checked>,
    ) -> Result<(ExtentFile, State, Checked), Error> {
        let unreadable = || Error::SnapshotUnreadable {
            path: path.to_path_buf(),
        };
        let damaged = |reason: String| Error::SnapshotDamaged {
            path: path.to_path_buf(),
            reason,
        };
        let meta = std::fs::metadata(path).map_err(|_| unreadable())?;
        let key = ImageKey::of(&meta);
        let checked = told == Some(key.checked()) || self.snapshots.contains(&key.checked());
        let opened = if checked {
            ExtentFile::open_unchecked(path)
        } else {
            ExtentFile::open(path)
        };
        let file = opened.map_err(|e| match e {
            poet_vm_layer::ExtentFileError::Format(f) => damaged(f.to_string()),
            poet_vm_layer::ExtentFileError::Io { .. } => unreadable(),
        })?;
        // The check read the file it opened; the identity must still be the path's.
        let now = file.file().metadata().map_err(|_| unreadable())?;
        if ImageKey::of(&now) != key {
            return Err(damaged(
                "the snapshot was replaced while it was being checked".into(),
            ));
        }
        self.mark_checked(key.checked());
        let extent = file
            .extents()
            .find(snapshot::STATE)
            .ok_or_else(|| damaged("no state".into()))?;
        let bytes = file.read(extent).map_err(|_| unreadable())?;
        let state = State::decode(&bytes).map_err(|unread| match unread {
            snapshot::Unread::OtherVersion => Error::SnapshotOutdated {
                what: "its state is of another version",
            },
            snapshot::Unread::Damaged => damaged("the state is not one".into()),
        })?;
        Ok((file, state, key.checked()))
    }

    /// Validate and map a read-only clone and restore the reader before asking
    /// for the request. The caller keeps the image and snapshot immutable until
    /// return. The callback owns its wait and must handle cancellation while
    /// blocked. Return None to abandon this request without running the guest.
    pub fn run_waiting_clone(
        &mut self,
        world: &World,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let Some(path) = &world.clone_of else {
            return Err(Error::SnapshotRefused {
                reason: "a waiting clone needs a snapshot",
            });
        };
        if world.layer.is_some() || !world.input.is_empty() {
            return Err(Error::SnapshotRefused {
                reason: "a waiting clone needs a read-only world with no input yet",
            });
        }
        poet_vm::preflight(world, poet_vm::Operation::Run)?;
        let _held = crate::qos::hold(world.priority)?;
        let mut panic = None;
        let result = self.run_clone(world, path, || {
            if world.cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                return None;
            }
            // Return the region for clearing before propagating a caller panic.
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(receive)) {
                Ok(bytes) => bytes,
                Err(payload) => {
                    panic = Some(payload);
                    None
                }
            }
        });
        if let Some(payload) = panic {
            std::panic::resume_unwind(payload);
        }
        result
    }

    /// Runs a clone of the snapshot at `path`: its memory mapped privately from the file, its
    /// thread's registers set, its waiting read answered with the world's input, then its
    /// threads run as any world's until the program ends.
    fn run_clone(
        &mut self,
        world: &World,
        path: &Path,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let image_path = world
            .image
            .as_deref()
            .ok_or(Error::Host { call: "no image" })?;
        let checked = self.check_image(image_path, world.base.as_deref(), &world.shared)?;
        let len = checked.span();
        let (snap, state, identity) = self.open_snapshot(path, world.checked)?;
        if state.sentry_digest != sentry_digest() {
            return Err(Error::SnapshotOutdated {
                what: "another sentry made it",
            });
        }
        self.keep_image(&checked)?;
        let digest = {
            let kept = self.image.as_ref().ok_or(Error::Host {
                call: "no kept image",
            })?;
            kept.image()
                .map_err(|e| Error::ImageDamaged {
                    path: image_path.to_path_buf(),
                    reason: e.to_string(),
                })?
                .digest()
        };
        if digest != state.image_digest || len != state.image_len {
            return Err(Error::SnapshotMismatch {
                what: "the clone's image is not the snapshot's",
            });
        }
        if (state.hwcap, state.hwcap2) != (self.caps.hwcap, self.caps.hwcap2)
            || state.sctlr != self.sctlr
        {
            return Err(Error::SnapshotMismatch {
                what: "this machine's processor is not the snapshot's",
            });
        }
        // SAFETY: a plain read of the machine's counter.
        if state.deterministic.is_none() && unsafe { mach_absolute_time() } < state.counter {
            return Err(Error::SnapshotMismatch {
                what: "the machine's clock is behind the snapshot's, as after a restart",
            });
        }
        if state.pool_len > self.pool_len {
            return Err(Error::SnapshotMismatch {
                what: "this machine gives a smaller pool than the snapshot's",
            });
        }
        if state.slot as usize >= poet_vm_linux::MAX_THREADS {
            return Err(Error::SnapshotDamaged {
                path: path.to_path_buf(),
                reason: "a thread slot past the last".into(),
            });
        }
        let saved = SavedLayer::read(&snap)?;
        if saved.is_some() != world.layer.is_some() {
            return Err(Error::SnapshotRefused {
                reason: "only a layered snapshot needs a new clone layer",
            });
        }
        let workers = if let Some(e) = snap.extents().find(snapshot::WORKERS) {
            let invalid = || Error::SnapshotDamaged {
                path: path.to_path_buf(),
                reason: "invalid parked threads".into(),
            };
            if e.len > ((poet_vm_linux::MAX_THREADS - 1) * Worker::SIZE) as u64 {
                return Err(invalid());
            }
            let workers = Worker::decode(&snap.read(e).map_err(|_| invalid())?, state.slot)
                .ok_or_else(invalid)?;
            if workers
                .iter()
                .any(|w| w.state.deterministic != state.deterministic)
            {
                return Err(invalid());
            }
            workers
        } else {
            Vec::new()
        };
        let ranges = snapshot::ranges(
            snap.extents()
                .iter()
                .filter(|e| !matches!(e.name, LAYER_DATA | LAYER_PATHS | snapshot::WORKERS))
                .map(|e| (e.name, e.offset, e.len)),
            state.pool_len,
        )
        .map_err(|reason| Error::SnapshotDamaged {
            path: path.to_path_buf(),
            reason: reason.into(),
        })?;
        let host_image = layer_image(world, image_path)?;
        let view = host_image.as_ref().map(|m| m.image());
        let prepare = self.prepare_clones && saved.is_none();
        let mut region = self.take_region(prepare.then_some(identity))?;
        if let Some(mark) = self.clone_probe {
            mark("ready");
        }
        let mut layer = None;
        let ran = (|| {
            if region.prepared.take().is_none() {
                for r in &ranges {
                    region.map_from_file(snap.file(), r.ipa, r.len, r.offset)?;
                }
            }
            let at = (CONTROL - REGION_BASE) as usize + 64;
            let base = if saved.is_some() { LAYER_BASE } else { 0 };
            if region.block.bytes()[at..at + 8] != base.to_le_bytes() {
                return Err(Error::SnapshotDamaged {
                    path: path.to_owned(),
                    reason: "layer and sentry disagree".into(),
                });
            }
            if let (Some(saved), Some(dest), Some(image)) = (saved, &world.layer, view.as_ref()) {
                let host = layer.insert(LayerHost::make(dest, image, false)?);
                saved.restore(&snap, host)?;
            }
            self.run_clone_in(&mut region, world, layer.as_mut(), &state, workers, receive)
        })();
        if let Some(layer) = layer {
            let path = layer.file.path().to_owned();
            layer.unmap();
            if ran.is_err() {
                let _ = std::fs::remove_file(path);
            }
        }
        // Never reuse a running world's private pages. Clear first, then prepare a
        // fresh mapping of the same open file while the caller is between calls.
        self.clearing = Some(if prepare && ran.is_ok() {
            crate::qos::spawn_alike(move || {
                let mut region = clear(region)?;
                for r in ranges {
                    region.map_from_file(snap.file(), r.ipa, r.len, r.offset)?;
                }
                region.prepared = Some(identity);
                Ok(region)
            })
        } else {
            crate::qos::spawn_alike(move || clear(region))
        });
        ran
    }

    fn run_clone_in(
        &mut self,
        region: &mut Region,
        world: &World,
        mut layer: Option<&mut LayerHost<'_, '_>>,
        state: &State,
        workers: Vec<Worker>,
        receive: impl FnOnce() -> Option<Vec<u8>>,
    ) -> Result<Outcome, Error> {
        let vcpu = self.vcpu;
        if let Some(mark) = self.clone_probe {
            mark("mapped");
        }
        // SAFETY: this platform's vCPU, on its own thread; nothing runs.
        unsafe { restore(vcpu, state, self.sctlr) }?;
        let mut input = Input {
            workers,
            bytes: receive().ok_or(Error::Cancelled)?,
            at: 0,
            pause: false,
        };
        // The read the world waited at is answered first: `x1` and `x2` are its buffer and length.
        let image = self
            .image
            .as_ref()
            .map_or(&[][..], |kept| kept.mapping.bytes());
        let ttbr0 = state.sys[4];
        let n = answer_input(
            region,
            image,
            ttbr0,
            state.regs[1],
            state.regs[2].min(poet_vm_linux::INPUT_READ),
            &mut input,
        )?;
        // SAFETY: as above.
        hv("hv_vcpu_set_reg", unsafe { hv_vcpu_set_reg(vcpu, X0, n) })?;
        if let Some(mark) = self.clone_probe {
            mark("restored");
        }
        let ended = self.run_threads(
            region,
            layer.as_deref_mut(),
            Ends::of(world),
            input,
            state.slot,
            Mode {
                clone_probe: self.clone_probe,
                seed: state.deterministic.map(|(position, _)| position),
                turn_time: state.deterministic.map_or(0, |(_, now)| now),
                ..Mode::default()
            },
        )?;
        if let Some(mark) = self.clone_probe {
            mark("ended");
        }
        if let Some(layer) = layer {
            layer.flush()?;
        }
        let record = read_result(region.block.bytes())?;
        Ok(Outcome {
            status: ended.status,
            output: ended.output,
            exits: ended.exits,
            reads: record.reads,
            elapsed_ticks: record.end.saturating_sub(record.start),
            frequency_hz: record.frequency,
            spills: ended.spills,
            spilled_bytes: ended.spilled_bytes,
            peak_memory: record.peak_blocks * BLOCK,
            counts: record.counts,
        })
    }

    /// The world with the program at `path` of its image as its program, found as `execve` finds
    /// it (ADR hf8d): from the working folder, each `#!` script replaced by its interpreter, with
    /// the interpreter, its argument and the script's path before the arguments after the first.
    fn program_of(&self, world: &World, image_path: &Path, path: &[u8]) -> Result<World, Error> {
        let kept = self.image.as_ref().ok_or(Error::Host {
            call: "no kept image",
        })?;
        let image = kept.image().map_err(|e| Error::ImageDamaged {
            path: image_path.to_path_buf(),
            reason: e.to_string(),
        })?;
        let dir = world.dir.as_deref().unwrap_or(b"/");
        let mut args = world.args.clone();
        let mut path = path.to_vec();
        for _ in 0..=poet_vm_linux::SCRIPT_REWRITES {
            let missing = || Error::ProgramNotFound {
                path: String::from_utf8_lossy(&path).into_owned(),
            };
            let full = match path.first() {
                Some(b'/') => path.clone(),
                Some(_) => [dir, b"/", &path].concat(),
                None => return Err(missing()),
            };
            let entry = entry_in(&image, &full).ok_or_else(missing)?;
            if entry.kind() != poet_vm_image::Kind::File || entry.mode() & 0o111 == 0 {
                return Err(missing());
            }
            let bytes = image.content(&entry).map_err(|_| missing())?;
            let Some((interp, arg)) = poet_vm_linux::script(bytes) else {
                return Ok(World {
                    program: bytes.to_vec(),
                    program_at: None,
                    args,
                    ..world.clone()
                });
            };
            // Linux's order: the interpreter, its argument, the script's path, then what came
            // after the old first word.
            let mut next = vec![interp.to_vec()];
            next.extend(arg.map(<[u8]>::to_vec));
            next.push(path.clone());
            next.extend(args.into_iter().skip(1));
            args = next;
            path = interp.to_vec();
        }
        Err(Error::ProgramNotFound {
            path: String::from_utf8_lossy(&path).into_owned(),
        })
    }

    /// Runs a world from its program; with `keep`, until it waits for input, kept at that path.
    fn run_fresh(&mut self, world: &World, keep: Option<&Path>) -> Result<Done, Error> {
        let image_path = world
            .image
            .as_deref()
            .ok_or(Error::Host { call: "no image" })?;
        let checked = self.check_image(image_path, world.base.as_deref(), &world.shared)?;
        let len = checked.span();
        // A program given as bytes is checked before the image is mapped: a file that is not one
        // is refused first. Its interpreter, if it names one, is read from the image. A program
        // named by its path is found in the image once it is mapped.
        if world.program_at.is_none() {
            elf::check(&world.program)?;
        }
        self.keep_image(&checked)?;
        let found = match &world.program_at {
            Some(path) => Some(self.program_of(world, image_path, path)?),
            None => None,
        };
        let world = found.as_ref().unwrap_or(world);
        if found.is_some() {
            elf::check(&world.program)?;
        }
        let (program, interp, image_digest) = {
            let kept = self.image.as_ref().ok_or(Error::Host {
                call: "no kept image",
            })?;
            let image = kept.image().map_err(|e| Error::ImageDamaged {
                path: image_path.to_path_buf(),
                reason: e.to_string(),
            })?;
            let image_digest = image.digest();
            let (mut program, interp) =
                elf::load(&world.program, &[PROGRAM, PROGRAM_LOW], |path| {
                    interpreter_in(&image, path)
                })?;
            if let Some(path) = &self.scoped_read {
                let refused = || Error::Host {
                    call: "unsealed read target",
                };
                let mut entry = image.root().map_err(|_| refused())?;
                for part in path[1..].split(|&b| b == b'/') {
                    entry = image
                        .find_child(&entry, part)
                        .map_err(|_| refused())?
                        .ok_or_else(refused)?;
                }
                if interp.is_some() || entry.kind() != poet_vm_image::Kind::File {
                    return Err(refused());
                }
            }
            if let Some(dir) = &world.dir
                && !is_folder_in(&image, dir)
            {
                return Err(Error::FolderNotFound {
                    path: String::from_utf8_lossy(dir).into_owned(),
                });
            }
            let caps = Mode::of(world, false).caps(self.caps);
            program.aux.hwcap = caps.hwcap;
            program.aux.hwcap2 = caps.hwcap2;
            (program, interp.map(<[u8]>::to_vec), image_digest)
        };
        if let Some(journal) = &mut self.journal {
            journal
                .get_mut()
                .expect("the journal lock")
                .bind(&world.program, image_digest)?;
        }
        // The image as carboy reads it, for the layer made over it. It was checked.
        let host_image = layer_image(world, image_path)?;
        let image_view = host_image.as_ref().map(|m| m.image());
        // The region first: it waits for the last world's clear, so nothing else runs meanwhile.
        let mut region = self.take_region(None)?;
        if let (Some(probe), Some(_)) = (self.probe, &world.layer) {
            probe("before-layer", crate::footprint::process_footprint());
        }
        let made = |path: &Path, image| match world.resume_layer {
            true => LayerHost::resume(path, image),
            false => LayerHost::make(path, image, self.compact_build),
        };
        let mut layer = match (&world.layer, image_view.as_ref()) {
            (Some(path), Some(image)) => match made(path, image) {
                Ok(l) => Some(l),
                Err(e) => {
                    // The region goes back to be cleared, as after any world.
                    self.clearing = Some(crate::qos::spawn_alike(move || clear(region)));
                    return Err(e);
                }
            },
            _ => None,
        };
        if let (Some(probe), Some(_)) = (self.probe, &layer) {
            probe("layer-made", crate::footprint::process_footprint());
        }
        let snapshot = keep.is_some();
        let keep = keep.map(|path| Keep {
            path,
            image_digest,
            image_len: len,
        });
        let outcome = self.run_world(
            &mut region,
            world,
            (&program, interp.as_deref()),
            len,
            layer.as_mut(),
            keep,
        );
        if let Some(layer) = layer {
            // The VM stops mapping the layer before its memory goes. A run that failed leaves no
            // layer file: its contents are not those of a whole run. An earlier run's layer stays
            // as of its last flush, which this run did not reach.
            let path = layer.file.path().to_path_buf();
            layer.unmap();
            let missed_pause = snapshot && matches!(outcome, Ok(Done::Ended(_)));
            if (outcome.is_err() || missed_pause) && !world.resume_layer {
                let _ = std::fs::remove_file(&path);
            }
        }
        // The region is cleared after the world, whether it ended or failed: the next world waits
        // for the clear, so it reads only zeros.
        self.clearing = Some(crate::qos::spawn_alike(move || clear(region)));
        outcome
    }
}

impl HvfPlatform {
    /// Waits for the last world's clear, and keeps its region for the next world.
    fn wait_clear(&mut self) -> Result<(), Error> {
        let Some(handle) = self.clearing.take() else {
            return Ok(());
        };
        match finish_clear(handle) {
            Ok(region) => {
                self.region = Some(region);
                Ok(())
            }
            Err(e) => {
                // A failed clear left its region dropped on the host side; the VM must not map the
                // freed range, and nothing runs now.
                unmap_region(self.pool_len as usize);
                Err(e)
            }
        }
    }

    /// A zeroed region, or fresh mappings of exactly the file this clone checked.
    fn take_region(&mut self, next: Option<Checked>) -> Result<Region, Error> {
        self.wait_clear()?;
        if let Some(mut region) = self.region.take() {
            if region.prepared.is_some() && region.prepared != next {
                region.prepared = None;
                if let Err(error) = region.unmap_files() {
                    unmap_region(self.pool_len as usize);
                    return Err(error);
                }
            }
            return Ok(region);
        }
        Region::new(self.pool_len)
    }

    /// Maps the image in the VM at the image's address, then its base after it on a host page,
    /// unless the kept image is this one. A different image is unmapped first, and dropped with
    /// its mapping.
    fn keep_image(&mut self, checked: &CheckedImage) -> Result<(), Error> {
        let key = checked.key();
        if self.image.as_ref().is_some_and(|kept| kept.key == key) {
            return Ok(());
        }
        if let Some(old) = self.image.take() {
            // SAFETY: the VM maps the old image at this address, and nothing runs now.
            unsafe { hv_vm_unmap(IMAGE_BASE, old.mapping.len) };
        }
        let span = round_up(checked.span(), HOST_PAGE) as usize;
        let mapping = if checked.base.is_none() && checked.shared.is_empty() {
            Mapping::file(&checked.file, span)?
        } else {
            let page = |len: u64| round_up(len, HOST_PAGE) as usize;
            let mut parts = vec![(&checked.file, page(checked.len))];
            parts.extend(
                checked
                    .base
                    .iter()
                    .chain(&checked.shared)
                    .map(|(f, _, len)| (f, page(*len))),
            );
            Mapping::files(&parts)?
        };
        // Fail before mapping, after the previous image has been unmapped.
        #[cfg(test)]
        recovery::check(&recovery::MAP, "hv_vm_map")?;
        // SAFETY: the mapping is kept in `self.image` for as long as the VM maps it.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(
                    mapping.ptr.cast(),
                    IMAGE_BASE,
                    mapping.len,
                    HV_MEMORY_READ | HV_MEMORY_EXEC,
                ),
            )?;
        }
        self.image = Some(KeptImage {
            key,
            mapping,
            image_len: checked.len,
            base: checked
                .base
                .as_ref()
                .map(|(_, _, len)| (checked.base_at(), *len)),
            shared: checked.shared_places(),
        });
        Ok(())
    }

    /// Loads the program into the region and runs it to its end.
    fn run_world(
        &mut self,
        region: &mut Region,
        world: &World,
        (program, interp): (&elf::Program, Option<&[u8]>),
        len: u64,
        mut layer: Option<&mut LayerHost<'_, '_>>,
        keep: Option<Keep<'_>>,
    ) -> Result<Done, Error> {
        let input = Input {
            workers: Vec::new(),
            bytes: world.input.clone(),
            at: 0,
            pause: keep.is_some(),
        };
        // The image mapping depends on the scope. Set it before building the
        // tables, including the empty list when reusing an ordinary world.
        let at = (READ_ONLY - REGION_BASE) as usize;
        let block = region.block.bytes_mut();
        if let Some(path) = &self.scoped_read {
            block[at] = poet_vm_linux::read_only::SINGLE_READ;
            block[at + 1..at + 1 + path.len()].copy_from_slice(path);
            block[at + 1 + path.len()] = 0;
        } else {
            read_only_list(world, &mut block[at..at + poet_vm_linux::read_only::MAX])?;
        }
        let (sp, random_at) = load_region(
            region,
            &world.program,
            interp,
            program,
            FirstStart {
                args: &world.args,
                env: &world.env,
                dir: world.dir.as_deref(),
            },
            len,
            layer.as_ref().map_or(0, |l| l.mapping.len as u64),
        )?;
        if let Some(layer) = layer.as_ref() {
            layer.write_control(region.block.bytes_mut());
        }
        let base = self
            .image
            .as_ref()
            .map_or([len, 0, 0], KeptImage::base_words);
        let at = (CONTROL_BASE - REGION_BASE) as usize;
        region.block.bytes_mut()[at..at + 24].copy_from_slice(&base.map(u64::to_le_bytes).concat());
        let shared = self.image.as_ref().map_or(&[][..], |kept| &kept.shared[..]);
        let at = (CONTROL_SHARED - REGION_BASE) as usize;
        region.block.bytes_mut()[at..at + 8].copy_from_slice(&(shared.len() as u64).to_le_bytes());
        let table = (layout::SHARED_TABLE - REGION_BASE) as usize;
        for (k, (place, len)) in shared.iter().enumerate() {
            let at = table + k * 16;
            region.block.bytes_mut()[at..at + 16]
                .copy_from_slice(&[place.to_le_bytes(), len.to_le_bytes()].concat());
        }
        // The heap: from the program's segments, on a 2 MiB boundary, to the stack's reserve.
        let loaded = program
            .segments
            .iter()
            .map(|s| s.vaddr + s.memsz)
            .max()
            .unwrap_or(program.range.0);
        // The break starts on a 2 MiB boundary, so it never shares a block with the segments.
        let heap_base = round_up(loaded, BLOCK);
        if heap_base >= program.range.1 {
            return Err(Error::SegmentOutside);
        }
        let pool_blocks = world_blocks(world, region.pool_blocks());
        let control = (CONTROL - REGION_BASE) as usize;
        let out = (CONTROL_MEMORY_OUT - REGION_BASE) as usize;
        region.block.bytes_mut()[out..out + 8].fill(0);
        region.block.bytes_mut()[control + 24..control + 48].copy_from_slice(
            &[heap_base, pool_blocks, self.warm_reserve]
                .map(u64::to_le_bytes)
                .concat(),
        );

        let mode = Mode::of(world, self.ring);
        // A deterministic world's `AT_RANDOM` comes from its seed too, from a stream of its own.
        if let Some(seed) = mode.seed {
            let mut random = [0u8; 16];
            Seeded::new(!seed).fill(&mut random);
            let image = self
                .image
                .as_ref()
                .map_or(&[][..], |kept| kept.mapping.bytes());
            let mut done = 0usize;
            for layout::Piece { at, len, .. } in
                program_pieces(region, image, TABLES, random_at, 16, true)?
            {
                // SAFETY: `[at, at + len)` lies in the pool, the program's stack the host just
                // wrote, and no vCPU runs.
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        random.as_ptr().add(done),
                        region.pool.ptr.add(at),
                        len,
                    );
                }
                done += len;
            }
        }
        let block = region.block.bytes_mut();
        let cpus = (CONTROL_CPUS - REGION_BASE) as usize;
        let world_cpus = if mode.seed.is_some() {
            DET_CPUS
        } else {
            world_cpus()
        }
        .min(world.cpus.map_or(u64::MAX, |n| u64::from(n.get())));
        block[cpus..cpus + 8].copy_from_slice(&world_cpus.to_le_bytes());
        let caps = (CONTROL_CAPS - REGION_BASE) as usize;
        let presented = mode.caps(self.caps);
        block[caps..caps + 16].copy_from_slice(
            &[presented.hwcap, presented.hwcap2]
                .map(u64::to_le_bytes)
                .concat(),
        );
        // A deterministic world: its flag, the memory it is told of, and its fixed wall clock.
        let det = (CONTROL_DETERMINISTIC - REGION_BASE) as usize;
        let (flag, ram) = match mode.seed {
            Some(_) => (1u64, DET_RAM.min(pool_blocks * BLOCK)),
            None => (0, 0),
        };
        block[det..det + 16].copy_from_slice(&[flag, ram].map(u64::to_le_bytes).concat());
        if mode.seed.is_some() {
            let epoch = (CONTROL_EPOCH - REGION_BASE) as usize;
            block[epoch..epoch + 8].copy_from_slice(&DET_EPOCH_NS.to_le_bytes());
        }

        // Whether the world has a port of its caller's, so its sockets make links.
        let open = (CONTROL_BOUNDARY - REGION_BASE) as usize;
        block[open..open + 8].copy_from_slice(&u64::from(world.boundary.is_open()).to_le_bytes());

        // The standard streams the caller gave, and which of them are sockets.
        let at = (CONTROL_STREAMS - REGION_BASE) as usize;
        block[at..at + 8].copy_from_slice(&standard_streams(world)?.to_le_bytes());

        // The ring's flag: 1 on, 0 off. The control block holds it at its own offset.
        let flag = (poet_vm_ring::CONTROL_RING_ON - REGION_BASE) as usize;
        block[flag..flag + 8].copy_from_slice(&u64::from(mode.ring).to_le_bytes());

        // SAFETY: the VM maps the region and the image, both kept by this platform.
        // SAFETY: the vCPU belongs to this platform and this thread.
        unsafe { self.start_registers(program.entry, sp, mode.counter_el0()) }?;
        let mut ended = self.run_threads(
            region,
            layer.as_deref_mut(),
            Ends::of(world),
            input,
            0,
            mode,
        )?;
        if let Some(paused) = ended.paused.take() {
            let Some(keep) = keep else {
                return Err(Error::Host {
                    call: "a world kept with no path",
                });
            };
            let state = State {
                image_digest: keep.image_digest,
                sentry_digest: sentry_digest(),
                image_len: keep.image_len,
                pool_len: region.pool.len as u64,
                hwcap: self.caps.hwcap,
                hwcap2: self.caps.hwcap2,
                sctlr: self.sctlr,
                warm_reserve: self.warm_reserve,
                ..paused.reader
            };
            let mut workers = Vec::new();
            for wait in paused.waits {
                let state = paused
                    .registers
                    .iter()
                    .find(|s| s.slot == wait.slot)
                    .cloned()
                    .ok_or(Error::SnapshotRefused {
                        reason: "a parked thread did not save its registers",
                    })?;
                workers.push(Worker {
                    state: State {
                        deterministic: paused.reader.deterministic,
                        ..state
                    },
                    wait,
                });
            }
            let saved = layer.map(LayerHost::snapshot_bytes).transpose()?;
            return write_snapshot(region, &state, keep.path, ended.output, saved, workers)
                .map(Done::Kept);
        }
        if let Some(layer) = layer {
            // The program has ended: the layer's file is written whole.
            layer.flush()?;
        }
        let record = read_result(region.block.bytes())?;
        Ok(Done::Ended(Outcome {
            status: ended.status,
            output: ended.output,
            exits: ended.exits,
            reads: record.reads,
            // Both ticks are the guest's counter, which the sentry read: the host's counter is
            // another clock, which stops while the Mac sleeps and the guest's does not.
            elapsed_ticks: record.end.saturating_sub(record.start),
            frequency_hz: record.frequency,
            spills: ended.spills,
            spilled_bytes: ended.spilled_bytes,
            peak_memory: record.peak_blocks * BLOCK,
            counts: record.counts,
        }))
    }
}

fn layer_image(world: &World, path: &Path) -> Result<Option<MappedImage>, Error> {
    if world.layer.is_none() {
        return Ok(None);
    }
    let mapped = match (world.base.as_deref(), world.shared.is_empty()) {
        (None, true) => MappedImage::open_unchecked(path),
        (Some(base), true) => MappedImage::open_on_unchecked(path, base),
        (base, false) => MappedImage::open_with_unchecked(
            path,
            base,
            &world
                .shared
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
        ),
    };
    mapped.map(Some).map_err(|e| Error::ImageDamaged {
        path: path.to_owned(),
        reason: e.to_string(),
    })
}

// Extent names below the first guest address, just after the CPU state.
const LAYER_DATA: u64 = 1;
const LAYER_PATHS: u64 = 2;

struct SavedLayer {
    data: poet_vm_image::extents::Extent,
    paths: poet_vm_image::extents::Extent,
}

impl SavedLayer {
    fn read(snap: &ExtentFile) -> Result<Option<Self>, Error> {
        let find = |name| snap.extents().iter().find(|e| e.name == name);
        match (find(LAYER_DATA), find(LAYER_PATHS)) {
            (None, None) => Ok(None),
            (Some(data), Some(paths)) if paths.len == LayerZone::PATHS_LEN as u64 => {
                Ok(Some(Self { data, paths }))
            }
            _ => Err(Error::SnapshotDamaged {
                path: snap.path().to_owned(),
                reason: "incomplete layer or descriptor paths".into(),
            }),
        }
    }

    fn restore(&self, snap: &ExtentFile, host: &mut LayerHost<'_, '_>) -> Result<(), Error> {
        let damaged = || Error::SnapshotDamaged {
            path: snap.path().to_owned(),
            reason: "invalid saved layer".into(),
        };
        let layout = host.file.layout();
        if !(layout.data_off..=layout.total).contains(&self.data.len) {
            return Err(damaged());
        }
        let bytes = host.mapping.bytes_mut();
        snap.file()
            .read_exact_at(&mut bytes[..layout.data_off as usize], self.data.offset)
            .map_err(|_| damaged())?;
        let start = host.paths_at as usize;
        snap.file()
            .read_exact_at(
                &mut bytes[start..start + LayerZone::PATHS_LEN],
                self.paths.offset,
            )
            .map_err(|_| damaged())?;
        // The guest already counts these pages as spilled. Back them with the clone's file
        // before any further write can copy a page or the final flush can skip it.
        let valid = host
            .file
            .apply(|layer| {
                let (used, spilled) = layer.data_pages();
                Ok(layer.layout() == layout && used == spilled)
            })
            .map_err(|_| damaged())?;
        if !valid {
            return Err(damaged());
        }
        let pages = host.file.spilled_bytes().map_err(|_| damaged())?;
        if pages.end != self.data.len {
            return Err(damaged());
        }
        // Stream the data to disk without populating the whole anonymous mapping.
        let mut buffer = vec![0; (pages.end - pages.start).min(1 << 20) as usize];
        let mut at = pages.start;
        while at < pages.end {
            let n = buffer.len().min((pages.end - at) as usize);
            snap.file()
                .read_exact_at(&mut buffer[..n], self.data.offset + at)
                .map_err(|_| damaged())?;
            host.reader
                .write_all_at(&buffer[..n], at)
                .map_err(|_| Error::LayerUnwritable {
                    path: host.file.path().to_owned(),
                })?;
            at += n as u64;
        }
        host.map_from_file(pages.start, pages.end - pages.start)
    }
}

/// Where a world is kept when it waits for input, and what a clone of it must match.
struct Keep<'p> {
    path: &'p Path,
    image_digest: [u8; 32],
    image_len: u64,
}

/// Writes the snapshot of a world that waits: its state, the sentry's block and every pool block
/// the world used, as runs, into a carboy file of extents at `path`.
fn write_snapshot(
    region: &Region,
    state: &State,
    path: &Path,
    output: Vec<u8>,
    saved: Option<(&[u8], &[u8])>,
    workers: Vec<Worker>,
) -> Result<Snapshot, Error> {
    let encoded = state.encode();
    let blocks = dirty_blocks(region.block.bytes(), region.pool_blocks());
    let runs = snapshot::runs(&blocks);
    let mut extents: Vec<(u64, &[u8])> = Vec::with_capacity(runs.len() + 2);
    extents.push((snapshot::STATE, &encoded));
    if let Some((data, paths)) = saved {
        extents.push((LAYER_DATA, data));
        extents.push((LAYER_PATHS, paths));
    }
    let mut parked = Vec::new();
    for worker in workers {
        worker.append(&mut parked);
    }
    if !parked.is_empty() {
        extents.push((snapshot::WORKERS, &parked));
    }
    extents.push((REGION_BASE, region.block.bytes()));
    for (first, count) in runs {
        let at = (first * BLOCK) as usize;
        let n = (count * BLOCK) as usize;
        extents.push((POOL_BASE + first * BLOCK, &region.pool.bytes()[at..at + n]));
    }
    let memory = extents[1..].iter().map(|(_, b)| b.len() as u64).sum();
    let unwritable = || Error::SnapshotUnwritable {
        path: path.to_path_buf(),
    };
    if saved.is_some() && path.symlink_metadata().is_ok() {
        return Err(unwritable());
    }
    let file = ExtentFile::write(path, &extents).map_err(|_| unwritable())?;
    // The file as it is now at `path`: open and read again after its rename into place.
    let key = ImageKey::of(&file.file().metadata().map_err(|_| unwritable())?);
    Ok(Snapshot {
        path: path.to_path_buf(),
        digest: file.digest(),
        checked: key.checked(),
        memory,
        output,
    })
}

/// The CPUs a world is told of: the host's, at most [`WORLD_CPUS`].
pub fn world_cpus() -> u64 {
    host_cpus().min(WORLD_CPUS)
}

/// The CPUs the host has, from `hw.activecpu`; 1 when it cannot say.
fn host_cpus() -> u64 {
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

/// What the sentry wrote at the end of a run.
struct Record {
    start: u64,
    end: u64,
    frequency: u64,
    reads: ReadSummary,
    /// The sentry's counts, when it kept them.
    counts: Option<Counts>,
    /// The most pool blocks the world held at once.
    peak_blocks: u64,
}

/// How the vCPU's run ended: the program's status, its output, the exits and the spills.
struct Ended {
    status: i32,
    output: Vec<u8>,
    exits: u64,
    spills: u64,
    spilled_bytes: u64,
    /// The registers of the thread that waited for input, when the world was kept there.
    paused: Option<Paused>,
}

/// The layer's memory as carboy's `LayerFile` sees it: the host's mapping of the guest's layer.
struct GuestLayer {
    ptr: *mut u8,
    len: usize,
}

impl AsRef<[u8]> for GuestLayer {
    fn as_ref(&self) -> &[u8] {
        // SAFETY: `ptr` is a mapping of at least `len` bytes, kept by the `LayerHost` that holds
        // this value; the guest does not run while the host reads it.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl AsMut<[u8]> for GuestLayer {
    fn as_mut(&mut self) -> &mut [u8] {
        // SAFETY: as for `as_ref`; the guest does not run while the host writes it.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

/// A world's layer on the host: the mapping the VM sees at `LAYER_BASE`, which holds
/// the layer and then the descriptors' paths, and carboy's file of the layer over it.
struct LayerHost<'i, 'a> {
    compact: bool,
    mapping: Mapping,
    file: LayerFile<'i, 'a, GuestLayer>,
    /// Maps spilled pages and, on new files, receives the snapshot's spilled bytes.
    reader: File,
    /// Where the paths start, from `LAYER_BASE`.
    paths_at: u64,
    mapped: bool,
}

impl<'i, 'a> LayerHost<'i, 'a> {
    fn snapshot_bytes(&mut self) -> Result<(&[u8], &[u8]), Error> {
        self.flush()?;
        let used = self
            .file
            .spilled_bytes()
            .map_err(|_| Error::LayerUnwritable {
                path: self.file.path().to_owned(),
            })?
            .end as usize;
        let bytes = self.mapping.bytes();
        let paths = self.paths_at as usize;
        Ok((&bytes[..used], &bytes[paths..paths + LayerZone::PATHS_LEN]))
    }

    /// Maps the layer's memory in the VM and makes the empty layer in it, with its file at `path`.
    fn make(
        path: &std::path::Path,
        image: &'i poet_vm_image::Image<'a>,
        compact: bool,
    ) -> Result<LayerHost<'i, 'a>, Error> {
        // A run makes its layer: a file that is there is refused, not truncated.
        if std::fs::symlink_metadata(path).is_ok() {
            return Err(Error::LayerExists {
                path: path.to_path_buf(),
            });
        }
        let capacity = if compact {
            Capacity {
                entries: 8192,
                path_bytes: 1 << 20,
                extents: 8192,
                data_pages: 1 << 14,
            }
        } else {
            LAYER_CAPACITY
        };
        let lay = poet_vm_image::layer::LayerLayout::new(capacity).ok_or(Error::Host {
            call: "the layer's layout",
        })?;
        let paths_at = round_up(lay.total, HOST_PAGE);
        let len = round_up(paths_at + LayerZone::PATHS_LEN as u64, BLOCK);
        let mapping = Mapping::anonymous(len as usize)?;
        // SAFETY: the mapping is kept by this value until `unmap` takes it out of the VM.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(mapping.ptr.cast(), LAYER_BASE, mapping.len, HV_MEMORY_RWX),
            )?;
        }
        let memory = GuestLayer {
            ptr: mapping.ptr,
            len: lay.total as usize,
        };
        let file = match LayerFile::create_in(path, image, capacity, layer_budget(compact), memory)
        {
            Ok(f) => f,
            Err(_) => {
                // SAFETY: mapped just above; nothing runs.
                unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
                return Err(Error::LayerUnwritable {
                    path: path.to_path_buf(),
                });
            }
        };
        let Ok(reader) = File::options().read(true).write(true).open(path) else {
            // SAFETY: mapped just above; nothing runs.
            unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
            return Err(Error::LayerUnwritable {
                path: path.to_path_buf(),
            });
        };
        Ok(LayerHost {
            compact,
            mapping,
            file,
            reader,
            paths_at,
            mapped: true,
        })
    }

    /// Maps the memory of the layer an earlier run wrote at `path` over `image` in the VM, and
    /// takes the layer up from its file as of its last flush: its tables are read into the
    /// memory, and its data pages are mapped from the file, privately and read-only, as a spill
    /// leaves them. A file that is not there, or is not a whole layer over this image, is
    /// `LayerRefused`, and nothing is mapped.
    fn resume(
        path: &std::path::Path,
        image: &'i poet_vm_image::Image<'a>,
    ) -> Result<LayerHost<'i, 'a>, Error> {
        let refused = || Error::LayerRefused {
            path: path.to_path_buf(),
        };
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return Err(refused());
        };
        if !meta.is_file() {
            return Err(refused());
        }
        let reader = File::open(path).map_err(|_| refused())?;
        let mut page = vec![0u8; poet_vm_image::PAGE as usize];
        std::os::unix::fs::FileExt::read_exact_at(&reader, &mut page, 0).map_err(|_| refused())?;
        let header = poet_vm_image::layer::FileHeader::read(&page, image).map_err(|_| refused())?;
        let lay = header.layout;
        let paths_at = round_up(lay.total, HOST_PAGE);
        let len = round_up(paths_at + LayerZone::PATHS_LEN as u64, BLOCK);
        if len > layout::LAYER_MAX {
            return Err(refused());
        }
        let mapping = Mapping::anonymous(len as usize)?;
        // SAFETY: the mapping is kept by this value until `unmap` takes it out of the VM.
        unsafe {
            hv(
                "hv_vm_map",
                hv_vm_map(mapping.ptr.cast(), LAYER_BASE, mapping.len, HV_MEMORY_RWX),
            )?;
        }
        let memory = GuestLayer {
            ptr: mapping.ptr,
            len: lay.total as usize,
        };
        let opened = LayerFile::open_in(path, image, LAYER_BUDGET, memory, Pages::Left)
            .and_then(|mut file| file.spilled_bytes().map(|range| (file, range)));
        let (file, range) = match opened {
            Ok(opened) => opened,
            Err(_) => {
                // SAFETY: mapped just above; nothing runs.
                unsafe { hv_vm_unmap(LAYER_BASE, mapping.len) };
                return Err(refused());
            }
        };
        let mut host = LayerHost {
            compact: false,
            mapping,
            file,
            reader,
            paths_at,
            mapped: true,
        };
        if let Err(e) = host.map_from_file(range.start, range.end - range.start) {
            host.unmap();
            return Err(e);
        }
        Ok(host)
    }

    /// Writes the layer's words of the control block (see `poet-vm-sentry`).
    fn write_control(&self, region: &mut [u8]) {
        let flag = (CONTROL_COMPACT - REGION_BASE) as usize;
        region[flag..flag + 8].copy_from_slice(&u64::from(self.compact).to_le_bytes());
        let at = (CONTROL - REGION_BASE) as usize + 64;
        let words = [
            LAYER_BASE,
            self.file.layout().total,
            u64::from(layer_budget(self.compact)),
            LAYER_BASE + self.paths_at,
        ];
        region[at..at + 32].copy_from_slice(&words.map(u64::to_le_bytes).concat());
    }

    /// Spills the data pages the sentry names, then maps them back from the file, privately and
    /// read-only, so they are clean file pages the world is not charged for.
    /// The guest is stopped.
    /// Gives the bytes spilled.
    fn spill(&mut self, first: u64, count: u64) -> Result<u64, Error> {
        let path = self.file.path().to_path_buf();
        let unwritable = || Error::LayerUnwritable { path: path.clone() };
        let (first, count) = (
            u32::try_from(first).map_err(|_| unwritable())?,
            u32::try_from(count).map_err(|_| unwritable())?,
        );
        let range = self.file.spill(first, count).map_err(|_| unwritable())?;
        let (start, len) = (range.start, range.end - range.start);
        self.map_from_file(start, len)?;
        Ok(len)
    }

    /// Replaces the layer's memory at `start`, `len` bytes, with the file's pages at the same
    /// offset, mapped privately and read-only, in the process and in the VM. The guest is
    /// stopped.
    fn map_from_file(&mut self, start: u64, len: u64) -> Result<(), Error> {
        if len == 0 {
            return Ok(());
        }
        if !start.is_multiple_of(HOST_PAGE)
            || !len.is_multiple_of(HOST_PAGE)
            || start + len > self.paths_at
        {
            return Err(Error::Host {
                call: "a spill that is not whole host pages of the layer",
            });
        }
        // SAFETY: the range lies in this mapping; it leaves the VM, is replaced by the file's
        // pages at the same offset, and comes back read-only. The guest does not run.
        unsafe {
            let at = self.mapping.ptr.add(start as usize);
            hv("hv_vm_unmap", hv_vm_unmap(LAYER_BASE + start, len as usize))?;
            let mapped = mmap(
                at.cast(),
                len as usize,
                PROT_READ,
                MAP_PRIVATE | MAP_FIXED,
                self.reader.as_raw_fd(),
                start as i64,
            );
            if mapped as isize == -1 || mapped.cast::<u8>() != at {
                return Err(Error::Host { call: "mmap" });
            }
            hv(
                "hv_vm_map",
                hv_vm_map(at.cast(), LAYER_BASE + start, len as usize, HV_MEMORY_READ),
            )?;
        }
        Ok(())
    }

    /// Writes the layer's file whole for a reader on this system: the host's page cache holds it,
    /// so no sync waits for the disk.
    fn flush(&mut self) -> Result<(), Error> {
        self.file
            .flush_unsynced()
            .map(|_| ())
            .map_err(|_| Error::LayerUnwritable {
                path: self.file.path().to_path_buf(),
            })
    }

    /// Takes the layer out of the VM; its memory goes when this value is dropped.
    fn unmap(mut self) {
        if self.mapped {
            // SAFETY: the VM maps the layer here, and nothing runs.
            unsafe { hv_vm_unmap(LAYER_BASE, self.mapping.len) };
            self.mapped = false;
        }
    }
}

fn layer_budget(compact: bool) -> u32 {
    if compact { 256 } else { LAYER_BUDGET }
}

/// Return an unused whole block. Only a successful replacement guarantees fresh zeroes.
fn give_back(region: &Region, addr: u64, len: u64, fresh: bool) -> Result<(), Error> {
    let pool = POOL_BASE..POOL_BASE + region.pool.len as u64;
    if !pool.contains(&addr) || len != BLOCK || !addr.is_multiple_of(BLOCK) {
        return Err(Error::GuestFault {
            syndrome: 3,
            far: addr,
        });
    }
    let at = (addr - POOL_BASE) as usize;
    // SAFETY: `at + BLOCK` lies in the pool, which this mapping owns; the VM does not run now.
    let ptr = unsafe { region.pool.ptr.add(at) };
    // SAFETY: the checked block belongs to the pool. The sentry has removed its guest
    // aliases and holds the allocation lock. Replace only after unmapping from the VM.
    unsafe {
        hv("hv_vm_unmap", hv_vm_unmap(addr, BLOCK as usize))?;
        if fresh {
            let mapped = mmap(
                ptr.cast(),
                BLOCK as usize,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON | MAP_FIXED,
                -1,
                0,
            );
            if mapped.cast::<u8>() != ptr {
                return Err(Error::Host { call: "mmap" });
            }
        } else if madvise(ptr.cast(), BLOCK as usize, MADV_FREE_REUSABLE) != 0 {
            return Err(Error::Host { call: "madvise" });
        }
        hv(
            "hv_vm_map",
            hv_vm_map(ptr.cast(), addr, BLOCK as usize, HV_MEMORY_RWX),
        )?;
    }
    Ok(())
}

fn read_result(region: &[u8]) -> Result<Record, Error> {
    let at = (RESULT - REGION_BASE) as usize;
    let word = |i: usize| {
        u64::from_le_bytes(
            region[at + i * 8..at + i * 8 + 8]
                .try_into()
                .expect("an 8-byte slice is a [u8; 8]"),
        )
    };
    if word(0) != MAGIC_RESULT {
        return Err(Error::Host {
            call: "the sentry's result block",
        });
    }
    Ok(Record {
        start: word(1),
        end: word(2),
        frequency: word(3),
        reads: ReadSummary {
            entries: word(4),
            misses: word(5),
            incomplete: word(6) != 0,
        },
        counts: (word(counts::FLAG_WORD) == 1).then(|| Counts {
            counters: counts::COUNTERS
                .iter()
                .enumerate()
                .map(|(i, c)| Count {
                    name: c.name,
                    unit: c.unit,
                    value: word(counts::FIRST_WORD + i),
                })
                .collect(),
        }),
        peak_blocks: word(counts::PEAK_WORD),
    })
}

/// Makes code the host wrote at `bytes` visible to the guest's instruction fetches: the
/// data cache is cleaned to the point of unification and the instruction cache invalidated, by
/// address, on every core. The guest's own invalidation at the program's start cannot clean a
/// line that is dirty in the host core's data cache.
fn host_wrote_code(bytes: &mut [u8]) {
    // SAFETY: cache maintenance over memory this process owns; no data changes.
    unsafe { sys_icache_invalidate(bytes.as_mut_ptr().cast(), bytes.len()) };
}

/// Copies `bytes` to the program's address `va`, backing each block it covers. With
/// `code`, the copy is made visible to instruction fetches.
fn poke(
    tables: &mut Tables<'_>,
    pool: &mut [u8],
    va: u64,
    bytes: &[u8],
    code: bool,
) -> Result<(), Error> {
    let mut done = 0usize;
    while done < bytes.len() {
        let at = va + done as u64;
        let n = ((BLOCK - at % BLOCK) as usize).min(bytes.len() - done);
        let off = (tables.back(at)? + at % BLOCK) as usize;
        pool[off..off + n].copy_from_slice(&bytes[done..done + n]);
        if code {
            host_wrote_code(&mut pool[off..off + n]);
        }
        done += n;
    }
    Ok(())
}

/// What the first program starts with: its arguments, its environment and its working folder.
#[derive(Clone, Copy)]
struct FirstStart<'a> {
    args: &'a [Vec<u8>],
    env: &'a [Vec<u8>],
    dir: Option<&'a [u8]>,
}

/// Puts the sentry, the control block, the tables, the program and its stack in the region; gives
/// the program's stack pointer. The program's blocks are backed by the pool's first blocks, and
/// the control block says how many, and how many tables are written.
fn load_region(
    region: &mut Region,
    file: &[u8],
    interp: Option<&[u8]>,
    program: &elf::Program,
    FirstStart { args, env, dir }: FirstStart<'_>,
    image_len: u64,
    layer_len: u64,
) -> Result<(u64, u64), Error> {
    if SENTRY.len() > (CONTROL - REGION_BASE) as usize {
        return Err(Error::Host {
            call: "the sentry does not fit its block",
        });
    }
    let pool_blocks = region.pool_blocks();
    let Region { block, pool, .. } = region;
    let block = block.bytes_mut();
    let pool = pool.bytes_mut();
    block[..SENTRY.len()].copy_from_slice(SENTRY);
    host_wrote_code(&mut block[..SENTRY.len()]);
    let control = (CONTROL - REGION_BASE) as usize;
    block[control..control + 24].copy_from_slice(
        &[
            MAGIC_CONTROL.to_le_bytes(),
            IMAGE_BASE.to_le_bytes(),
            image_len.to_le_bytes(),
        ]
        .concat(),
    );
    // No layer unless the platform writes its words after this.
    block[control + 64..control + 104].fill(0);
    // The wall clock at the run's start, which every clock the program reads counts from.
    let epoch_ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos().min(i64::MAX as u128) as u64);
    block[control + 56..control + 64].copy_from_slice(&epoch_ns.to_le_bytes());
    let mut tables = Tables::write(block, image_len, layer_len, pool_blocks)?;
    for seg in &program.segments {
        let source = match seg.from {
            elf::From::Program => file,
            elf::From::Interpreter => interp.ok_or(Error::Host {
                call: "a segment of an interpreter that was not read",
            })?,
        };
        let from = seg.offset as usize;
        let end = seg
            .vaddr
            .checked_add(seg.memsz)
            .ok_or(Error::SegmentOutside)?;
        if seg.vaddr < program.range.0 || end > program.range.1 {
            return Err(Error::SegmentOutside);
        }
        // Every block of the segment is backed, its zero-filled tail too.
        let mut at = seg.vaddr / BLOCK * BLOCK;
        while at < end {
            // The segment's own address in its first block, which may start below the program's
            // memory: a program at 0x10000 is in the first block.
            tables.back(at.max(seg.vaddr))?;
            at += BLOCK;
        }
        poke(
            &mut tables,
            pool,
            seg.vaddr,
            &source[from..from + seg.filesz as usize],
            true,
        )?;
    }
    let default_args = [b"program".to_vec()];
    let args = if args.is_empty() {
        &default_args[..]
    } else {
        args
    };
    let (sp, random_at, dir_at) = write_stack(
        &mut tables,
        pool,
        FirstStart { args, env, dir },
        &program.aux,
    )?;
    let (loaded, used) = (tables.loaded(), tables.used() as u64);
    if program.segments.len() > 32 {
        return Err(Error::Host {
            call: "too many ELF segments",
        });
    }
    let seg_base = (SEGMENTS_TABLE - REGION_BASE) as usize;
    block[seg_base..seg_base + 8].copy_from_slice(&(program.segments.len() as u64).to_le_bytes());
    for (i, seg) in program.segments.iter().enumerate() {
        let row = seg_base + 8 + i * 24;
        block[row..row + 24].copy_from_slice(
            &[seg.vaddr, seg.memsz, seg.prot()]
                .map(u64::to_le_bytes)
                .concat(),
        );
    }
    block[control + 104..control + 120]
        .copy_from_slice(&[loaded, used].map(u64::to_le_bytes).concat());
    let at = (CONTROL_DIR - REGION_BASE) as usize;
    let dir_len = dir.map_or(0, |d| d.len() as u64);
    block[at..at + 16].copy_from_slice(&[dir_at, dir_len].map(u64::to_le_bytes).concat());
    Ok((sp, random_at))
}

/// The pool blocks a world may use: the region's, or fewer for its memory ceiling (ADR 2qux).
fn world_blocks(world: &World, region_blocks: u64) -> u64 {
    world
        .memory
        .map_or(region_blocks, |bytes| (bytes / BLOCK).min(region_blocks))
}

/// The memory the world may use, when the sentry found none left for it (ADR 2qux).
fn out_of_memory(region: &Region) -> Option<u64> {
    let block = region.block.bytes();
    let word = |addr: u64| {
        let at = (addr - REGION_BASE) as usize;
        u64::from_le_bytes(block[at..at + 8].try_into().expect("8 bytes"))
    };
    (word(CONTROL_MEMORY_OUT) != 0).then(|| word(CONTROL + 32) * BLOCK)
}

/// Writes the world's paths that take no write into `out`, the sentry's area for them (ADR rncn).
fn read_only_list(world: &World, out: &mut [u8]) -> Result<(), Error> {
    use poet_vm_linux::read_only::{Refused, encode};
    for path in &world.read_only {
        if encode([path.as_slice()], out) == Err(Refused::NotAbsolute) {
            return Err(Error::ReadOnlyPathRefused {
                path: String::from_utf8_lossy(path).into_owned(),
            });
        }
    }
    encode(world.read_only.iter().map(Vec::as_slice), out)
        .map(drop)
        .map_err(|_| Error::ReadOnlyPathRefused {
            path: String::new(),
        })
}

/// The control word of the world's standard streams (ADR hf8d): a bit for each of descriptors 0 to
/// 2 the caller gave a stream, and in the next byte a bit for each that is a socket.
fn standard_streams(world: &World) -> Result<u64, Error> {
    let mut word = 0u64;
    for n in 0..3u8 {
        let Some(stream) = world.streams.as_ref().and_then(|s| s.of(n)) else {
            continue;
        };
        let kind =
            crate::links::stream_kind(stream.as_fd()).ok_or(Error::StreamUnusable { stream: n })?;
        let socket = kind == crate::links::StreamKind::Socket;
        let terminal = kind == crate::links::StreamKind::Terminal;
        word |= 1 << n | u64::from(socket) << (8 + n) | u64::from(terminal) << (16 + n);
    }
    Ok(word)
}

/// The most symbolic links followed to find an interpreter, as Linux's own limit.
const MAX_LINKS: usize = 40;

/// The bytes of the interpreter at `path` in the image.
fn interpreter_in<'a>(image: &poet_vm_image::Image<'a>, path: &[u8]) -> Result<&'a [u8], Error> {
    let missing = || Error::InterpreterNotFound {
        path: String::from_utf8_lossy(path).into_owned(),
    };
    let file = entry_in(image, path).ok_or_else(missing)?;
    if file.kind() != poet_vm_image::Kind::File {
        return Err(missing());
    }
    image.content(&file).map_err(|_| missing())
}

/// Whether `path`, an absolute path, is a folder of the image.
fn is_folder_in(image: &poet_vm_image::Image<'_>, path: &[u8]) -> bool {
    path.first() == Some(&b'/')
        && entry_in(image, path).is_some_and(|e| e.kind() == poet_vm_image::Kind::Folder)
}

/// The entry at `path` in the image, following its symbolic links as Linux does: a link's target
/// is taken from the root when absolute, from the link's folder otherwise.
fn entry_in<'a>(image: &poet_vm_image::Image<'a>, path: &[u8]) -> Option<poet_vm_image::Entry<'a>> {
    // The folders walked so far, as entries from the root; a file ends the walk.
    let root = image.root().ok()?;
    let mut stack = vec![root];
    let mut rest: Vec<Vec<u8>> = path
        .split(|b| *b == b'/')
        .filter(|p| !p.is_empty())
        .rev()
        .map(<[u8]>::to_vec)
        .collect();
    let mut links = 0;
    while let Some(name) = rest.pop() {
        match name.as_slice() {
            b"." => continue,
            b".." => {
                if stack.len() > 1 {
                    stack.pop();
                }
                continue;
            }
            _ => {}
        }
        let folder = stack.last()?;
        if folder.kind() != poet_vm_image::Kind::Folder {
            return None;
        }
        let entry = image.find_child(folder, &name).ok()??;
        match entry.kind() {
            poet_vm_image::Kind::Symlink => {
                links += 1;
                if links > MAX_LINKS {
                    return None;
                }
                let target = image.link_target(&entry).ok()?;
                if target.first() == Some(&b'/') {
                    stack.truncate(1);
                }
                rest.extend(
                    target
                        .split(|b| *b == b'/')
                        .filter(|p| !p.is_empty())
                        .rev()
                        .map(<[u8]>::to_vec),
                );
            }
            _ => stack.push(entry),
        }
    }
    stack.pop()
}

/// Writes the program's arguments and its initial stack at the top of its stack, the way Linux
/// lays out `argc`, `argv`, `envp` and `auxv` (`poet_vm_linux::elf::write_stack`, which the
/// sentry's `execve` uses too), with the world's environment (ADR hf8d). The working folder's
/// path, when there is one, is above it, ended by a zero, where the sentry reads it to change to
/// it before the program runs. Gives the stack pointer, where `AT_RANDOM`'s bytes are, and where
/// the folder's path is (0 for none). The stack's top block is backed here; the rest is backed
/// when the program touches it.
fn write_stack(
    tables: &mut Tables<'_>,
    pool: &mut [u8],
    FirstStart { args, env, dir }: FirstStart<'_>,
    aux: &elf::Aux,
) -> Result<(u64, u64, u64), Error> {
    let mut top = STACK_END - 64;
    let mut dir_at = 0;
    if let Some(dir) = dir {
        let room = (dir.len() as u64 + 1).next_multiple_of(16);
        if room > BLOCK / 4 {
            return Err(Error::SegmentOutside);
        }
        top -= room;
        let mut bytes = dir.to_vec();
        bytes.push(0);
        poke(tables, pool, top, &bytes, false)?;
        dir_at = top;
    }
    // AT_RANDOM's 16 bytes, which the C library seeds its stack guard and pointer guard from.
    let mut random = [0u8; 16];
    getrandom(&mut random)?;
    let strings = || args.iter().map(Vec::as_slice);
    let vars = || env.iter().map(Vec::as_slice);
    let execfn = args.first().map_or(&b""[..], Vec::as_slice);
    let len = poet_vm_linux::elf::stack_len(strings(), vars(), execfn);
    // The arguments, the environment and the folder's path fit the stack's top block.
    if len as u64 > top - (STACK_END - BLOCK) {
        return Err(Error::SegmentOutside);
    }
    let mut out = vec![0u8; len];
    let stack =
        poet_vm_linux::elf::write_stack(&mut out, top, strings(), vars(), execfn, aux, random)
            .map_err(|_| Error::SegmentOutside)?;
    let floor = top - len as u64;
    poke(
        tables,
        pool,
        stack.sp,
        &out[(stack.sp - floor) as usize..],
        false,
    )?;
    Ok((stack.sp, stack.random_at, dir_at))
}

impl HvfPlatform {
    /// Opt in for small builds on newly created layers only. Bound the layer to
    /// 8192 entries and extents, 1 MiB of paths and 256 MiB of data.
    /// Spill data above 4 MiB.
    /// Empty pool blocks are replaced immediately. Larger builds can exhaust
    /// the layer sooner. Resumed layers keep their existing capacity.
    pub fn with_compact_build(mut self) -> Self {
        self.compact_build = true;
        self
    }

    /// The same platform with another warm reserve, in bytes. For measurements and tests of the
    /// give-back: a world's default is [`WARM_RESERVE`].
    pub fn with_warm_reserve(mut self, bytes: u64) -> HvfPlatform {
        self.warm_reserve = bytes;
        self
    }

    /// The same platform with the remap after a boundary call on or off. Off is the
    /// control of a measurement: the host's second charge then stays.
    pub fn with_remap(mut self, on: bool) -> HvfPlatform {
        self.remap = on;
        self
    }

    /// The same platform with the ring for the sentry's writes on or off. On, a host
    /// thread answers the writes while a burst lasts; off, every write is an ordinary call.
    pub fn with_ring(mut self, on: bool) -> HvfPlatform {
        self.ring = on;
        self
    }

    /// What the last world's ring responder did, or `None` when the ring was off.
    pub fn last_ring_stats(&self) -> Option<crate::ring::Stats> {
        self.last_ring
    }

    /// Give deterministic worlds fixed user-instruction turns. Single stepping is slow.
    /// Other worlds and the default cooperative scheduler are unchanged.
    pub fn with_instruction_quantum(mut self, steps: std::num::NonZeroU32) -> Self {
        self.quantum = Some(steps);
        self
    }

    /// Restrict sentry samples to a leaf and report its caller's branch instruction.
    /// Use only with a leaf that preserves the link register.
    pub fn with_sample_callers(mut self, leaf: std::ops::Range<u64>) -> Self {
        self.sample_callers = Some(leaf);
        self
    }

    /// The same platform with a sampler: every `every`, each vCPU of a world that is in
    /// a run is stopped for a moment and its program counter recorded. For profiles only: each
    /// sample costs the world an exit.
    pub fn with_samples(mut self, every: std::time::Duration) -> HvfPlatform {
        self.sample_every = Some(every);
        self
    }

    /// What the last world's sampler saw, or `None` without [`HvfPlatform::with_samples`].
    pub fn last_profile(&self) -> Option<&crate::sample::Profile> {
        self.last_profile.as_ref()
    }

    /// The same platform with a footprint probe, called at `before-read`, `read` and `remapped`
    /// around each boundary write, at `before-spill` and `spilled` around each spill of
    /// a layer, and at `before-layer` and `layer-made` around making one. For
    /// measurements and tests only.
    pub fn with_footprint_probe(mut self, probe: fn(&'static str, u64)) -> HvfPlatform {
        self.probe = Some(probe);
        self
    }

    /// Marks clone phases for measurements. The marks follow
    /// validation and region acquisition, mapping, register and input restoration,
    /// and guest execution. The reader marks `enter` before its run loop and
    /// the first vCPU back marks `exit`. The `output` mark is on the first guest
    /// writer's thread, after copying bytes. A failed clone may stop early.
    pub fn with_clone_probe(mut self, probe: fn(&'static str)) -> HvfPlatform {
        self.clone_probe = Some(probe);
        self
    }

    /// Asks the host to read ahead the caller-supplied read-set byte ranges of `world`'s images
    /// through their file descriptors (`F_RDADVISE`), never through a mapping, so nothing is
    /// charged twice to the process's physical footprint. `HvfPlatform` retains no read set
    /// between runs.
    ///
    /// Pass ranges obtained from `poet_vm_image::ReadSet::ranges(&image)`. Returns the total
    /// number of advisory calls issued across the image, its base, and its shared images.
    pub fn read_ahead_image(
        &self,
        world: &World,
        ranges: &[(poet_vm_image::Holder, u64, u64)],
    ) -> Result<usize, Error> {
        let mut main_ranges = Vec::new();
        let mut base_ranges = Vec::new();
        let mut shared_ranges: Vec<Vec<(u64, u64)>> = vec![Vec::new(); world.shared.len()];
        for &(holder, off, len) in ranges {
            match holder {
                poet_vm_image::Holder::Image => main_ranges.push((off, len)),
                poet_vm_image::Holder::Base => base_ranges.push((off, len)),
                poet_vm_image::Holder::Shared(idx) => {
                    if let Some(slot) = shared_ranges.get_mut(usize::from(idx)) {
                        slot.push((off, len));
                    }
                }
            }
        }
        let mut calls = 0usize;
        if !main_ranges.is_empty()
            && let Some(path) = world.image.as_deref()
        {
            calls += crate::readahead::read_ahead_file(path, &main_ranges)?;
        }
        if !base_ranges.is_empty()
            && let Some(path) = world.base.as_deref()
        {
            calls += crate::readahead::read_ahead_file(path, &base_ranges)?;
        }
        for (path, spans) in world.shared.iter().zip(&shared_ranges) {
            if !spans.is_empty() {
                calls += crate::readahead::read_ahead_file(path, spans)?;
            }
        }
        Ok(calls)
    }

    /// Prepare clean private mappings after successful read-only clones. Use for
    /// repeated clones of a stable snapshot. Keep the file immutable for the
    /// lifetime of the platform. A different file or fresh world discards the
    /// preparation. Every call still checks the snapshot and image.
    pub fn with_prepared_clones(mut self) -> HvfPlatform {
        self.prepare_clones = true;
        self
    }

    /// Sets the registers of a world's start: the sentry's entry, which starts the program at
    /// `entry` with its stack at `sp`.
    unsafe fn start_registers(
        &mut self,
        entry: u64,
        sp: u64,
        counter_el0: bool,
    ) -> Result<(), Error> {
        let vcpu = self.vcpu;
        // SAFETY: the vCPU belongs to this platform and this thread; the registers are set before
        // the run.
        unsafe {
            set_system(vcpu, self.sctlr, counter_el0)?;
            sys(vcpu, SP_EL1, SENTRY_STACK_TOP)?;
            sys(vcpu, TPIDR_EL1, 0)?;
            sys(vcpu, SP_EL0, sp)?;
            sys(vcpu, ELR_EL1, entry)?;
            sys(vcpu, SPSR_EL1, 0x340)?;
            for r in X0..=X30 {
                hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, r, 0))?;
            }
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, SENTRY_START))?;
            hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, 0x3c5))
        }
    }

    /// Runs the world's threads until the program ends, from the registers already set: the
    /// first, in thread slot `slot`, on this platform's vCPU, here, and each one the program starts
    /// on a vCPU of its own, on a host thread of its own. A cancel ends the world as a fault does.
    fn run_threads(
        &mut self,
        region: &Region,
        layer: Option<&mut LayerHost<'_, '_>>,
        ends: Ends<'_>,
        mut input: Input,
        slot: u32,
        mode: Mode,
    ) -> Result<Ended, Error> {
        let workers = std::mem::take(&mut input.workers);
        let (cancel, boundary) = (ends.cancel, ends.boundary);
        let ring = mode.ring;
        let vcpu = self.vcpu;
        // The world's output, shared with the ring's thread: a write by either goes here in order.
        let out = std::sync::Arc::new(Mutex::new(Vec::new()));
        let image = self
            .image
            .as_ref()
            .map_or((0, 0), |kept| (kept.mapping.ptr as usize, kept.mapping.len));
        let responder = ring.then(|| {
            crate::ring::Responder::start(
                crate::ring::Guest {
                    block: region.block.ptr as usize,
                    pool: region.pool.ptr as usize,
                    pool_len: region.pool.len,
                    image: image.0,
                    image_len: image.1,
                },
                out.clone(),
                self.remap,
            )
        });
        let spares = self.spares.as_ref().ok_or(Error::Host {
            call: "no kept vCPUs",
        })?;
        let shared = Shared {
            journal: self.journal.as_ref(),
            clone_probe: mode.clone_probe,
            spares,
            jobs: std::sync::Arc::default(),
            region,
            image,
            layer: Mutex::new(layer),
            out: out.clone(),
            responder: Mutex::new(responder),
            crew: Arc::default(),
            remap: self.remap,
            probe: self.probe,
            waits: self.waits.as_ref(),
            samples: self.sample_every.map(|_| Arc::default()),
            sample_callers: self.sample_callers.clone(),
            sctlr: self.sctlr,
            exits: AtomicU64::new(0),
            spills: AtomicU64::new(0),
            spilled_bytes: AtomicU64::new(0),
            input: Mutex::new(input),
            links: crate::links::Links::new(boundary.clone(), mode.seed.is_some(), ends.streams)?,
            paused: Mutex::new(None),
            random: mode.seed.map(|seed| Mutex::new(Seeded::new(seed))),
            quantum: mode.seed.and(self.quantum),
            counter_el0: mode.counter_el0(),
        };
        let exit = self.exit;
        if mode.seed.is_some() {
            shared.crew.take_turns();
            if mode.turn_time != 0 {
                shared.crew.restore_time(mode.turn_time);
            }
        }
        shared.crew.join(slot, vcpu);
        // Install the whole queue before any guest can issue a wake.
        let mut gates = Vec::new();
        for worker in workers {
            shared.crew.enqueue_saved(worker.wait);
            let (tx, rx) = std::sync::mpsc::channel();
            if start_thread(ThreadStart::Saved(Box::new(worker), rx), &shared) != 0 {
                finish(
                    &shared,
                    Err(Error::Host {
                        call: "restore a parked worker",
                    }),
                );
                break;
            }
            gates.push(tx);
        }
        for gate in gates {
            if !shared.crew.ending() {
                let _ = gate.send(());
            }
        }
        // From here a cancel ends the world, with every vCPU that runs stopped; one made already
        // ends it before the first instruction.
        let watch = cancel.map(|c| {
            let crew = shared.crew.clone();
            c.watch(move || stop(&crew.finish(Err(Error::Cancelled))))
        });
        // A signal from outside is set in the control block's word, and every wait is cut short so
        // the sentry finds it (ADR hku3).
        let outside = (CONTROL_OUTSIDE - REGION_BASE) as usize;
        let word = region.block.ptr as usize + outside;
        let signal_watch = ends.signals.map(|s| {
            let crew = shared.crew.clone();
            s.watch(move |signal| {
                // SAFETY: the word lies in the sentry's block, mapped until the world ends, which
                // is after this watch is dropped; it is aligned, and the sentry takes it only
                // atomically.
                let word = unsafe { &*(word as *const std::sync::atomic::AtomicU64) };
                word.fetch_or(1 << signal.number(), Ordering::AcqRel);
                crew.interrupt_all();
                crew.request_irq(None, stop);
            })
        });
        // The sampler, on a thread of its own until the world ends.
        let sampler = self
            .sample_every
            .zip(shared.samples.clone())
            .map(|(every, samples)| {
                let crew = shared.crew.clone();
                std::thread::spawn(move || {
                    samples.run(every, || crew.ending(), || crew.running(), stop);
                    samples
                })
            });
        if let Some(mark) = mode.clone_probe {
            mark("enter");
        }
        // SAFETY: this platform's vCPU, on its own thread.
        let left = unsafe { serve(vcpu, slot, exit, &shared) };
        shared.crew.leave(slot);
        finish(&shared, left);
        let end = shared.crew.wait_end(slot, STOP_EVERY, stop);
        drop(signal_watch);
        drop(watch);
        self.last_profile = match (sampler, self.sample_every) {
            (Some(thread), Some(every)) => {
                if let Some(samples) = &shared.samples {
                    samples.end();
                }
                let samples = thread.join().map_err(|_| Error::Host {
                    call: "the sampler",
                })?;
                Some(samples.profile(every))
            }
            _ => None,
        };
        // Every thread has left the world; the kept vCPUs that ran them finish their jobs before
        // `shared`, which the jobs borrow, goes.
        shared.jobs.wait_none();
        // Every thread has ended: stop the ring's thread before the output is taken, as it may
        // still be answering a request whose bytes are in `out`.
        let responder = shared.responder.lock().expect("the responder lock").take();
        self.last_ring = match responder {
            Some(r) => Some(r.finish()?),
            None => None,
        };
        let status = end?;
        let output = std::mem::take(&mut *out.lock().expect("the output lock"));
        let paused = shared.paused.lock().expect("the pause lock").take();
        Ok(Ended {
            status,
            output,
            exits: shared.exits.into_inner(),
            spills: shared.spills.into_inner(),
            spilled_bytes: shared.spilled_bytes.into_inner(),
            paused,
        })
    }
}

/// The jobs given to kept vCPUs in a world and not yet ended. Held by each job, so a
/// job's last use of it outlives the world's `Shared`.
#[derive(Default)]
struct Jobs {
    running: Mutex<usize>,
    ended: std::sync::Condvar,
}

impl Jobs {
    fn begin(&self) {
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) += 1;
    }

    fn end(&self) {
        let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
        *n -= 1;
        self.ended.notify_all();
    }

    fn wait_none(&self) {
        let mut n = self.running.lock().unwrap_or_else(|e| e.into_inner());
        while *n > 0 {
            n = self.ended.wait(n).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Ends a job when dropped, so a job that panics ends too.
struct JobEnd(std::sync::Arc<Jobs>);

impl Drop for JobEnd {
    fn drop(&mut self) {
        self.0.end();
    }
}

/// What the host threads of one world share.
struct Shared<'w, 'l, 'a, 'b> {
    journal: Option<&'w Mutex<crate::journal::Journal>>,
    clone_probe: Option<fn(&'static str)>,
    waits: Option<&'w Trace>,
    spares: &'w Spares<Vcpu>,
    jobs: std::sync::Arc<Jobs>,
    region: &'w Region,
    /// The image's mapping, as its address and length: file pages name it.
    image: (usize, usize),
    layer: Mutex<Option<&'l mut LayerHost<'a, 'b>>>,
    out: std::sync::Arc<Mutex<Vec<u8>>>,
    responder: Mutex<Option<crate::ring::Responder>>,
    crew: Arc<Crew<Error>>,
    remap: bool,
    probe: Option<fn(&'static str, u64)>,
    /// The world's samples, when a profile is asked for.
    samples: Option<Arc<crate::sample::Samples>>,
    sample_callers: Option<std::ops::Range<u64>>,
    sctlr: u64,
    exits: AtomicU64,
    spills: AtomicU64,
    spilled_bytes: AtomicU64,
    /// The world's standard input.
    input: Mutex<Input>,
    /// The world's links, which its boundary port gave (ADR nz4h).
    links: crate::links::Links,
    /// The registers of the thread that waited for input, when the world is kept there.
    paused: Mutex<Option<Paused>>,
    /// The random bytes of a deterministic world, from its seed.
    random: Option<Mutex<Seeded>>,
    quantum: Option<std::num::NonZeroU32>,
    /// Whether the program may read the counter itself (not in a deterministic world).
    counter_el0: bool,
}

// SAFETY: the region's and the layer's raw pointers are to mappings that outlive every host thread
// of the world (they are joined in `step`). The layer is reached only under its mutex. The pool is
// memory the guest's threads share as on any machine, and the host writes only the buffers a
// stopped vCPU named.
unsafe impl Sync for Shared<'_, '_, '_, '_> {}

impl Shared<'_, '_, '_, '_> {
    /// The image, as the VM maps it, read-only.
    fn image(&self) -> &[u8] {
        // SAFETY: the platform keeps the image's mapping for as long as the VM maps it, which
        // outlives every host thread of the world; nothing writes it.
        unsafe { std::slice::from_raw_parts(self.image.0 as *const u8, self.image.1) }
    }
}

/// How one vCPU's loop ended.
enum Leave {
    /// The program ended the world, with this status.
    Group(i32),
    /// This thread ended; the world goes on.
    Thread,
    /// The world is ending: the vCPU was stopped.
    Stopped,
}

/// Ends the world when a vCPU's loop ended it, and stops the vCPUs that still run.
fn finish(shared: &Shared<'_, '_, '_, '_>, left: Result<Leave, Error>) {
    match left {
        Ok(Leave::Group(status)) => stop(&shared.crew.finish(Ok(status))),
        Err(e) => stop(&shared.crew.finish(Err(e))),
        Ok(Leave::Thread | Leave::Stopped) => {}
    }
}

/// Stops the runs of `vcpus`: each returns with `EXIT_CANCELED`. A vCPU that has just ended is
/// ignored by Hypervisor.framework.
fn stop(vcpus: &[u64]) {
    // SAFETY: the IDs are of vCPUs of this VM; `hv_vcpus_exit` may be called from any thread.
    unsafe { hv_vcpus_exit(vcpus.as_ptr(), vcpus.len() as u32) };
}

/// Set the virtual IRQ level on the owning thread before guest entry.
fn set_irq(vcpu: u64, raised: bool) -> Result<(), Error> {
    // SAFETY: this thread owns the stopped vCPU. HV_INTERRUPT_TYPE_IRQ is zero.
    hv("hv_vcpu_set_pending_interrupt", unsafe {
        hv_vcpu_set_pending_interrupt(vcpu, 0, raised)
    })
}

/// Reads the SIMD register `q` of `vcpu`.
unsafe fn get_simd(vcpu: u64, q: u32) -> Result<[u8; 16], Error> {
    let mut v = [0u8; 16];
    // SAFETY: the caller owns the vCPU, on this thread; the value is 16 bytes.
    hv("hv_vcpu_get_simd_fp_reg", unsafe {
        hv_vcpu_get_simd_fp_reg(vcpu, q, &mut v)
    })?;
    Ok(v)
}

/// Sets the SIMD register `q` of `vcpu`. The framework takes the 16 bytes in `v0`, by the C
/// calling convention for a vector, so the call is made here.
unsafe fn set_simd(vcpu: u64, q: u32, value: &[u8; 16]) -> Result<(), Error> {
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
unsafe fn set_system(vcpu: u64, sctlr: u64, counter_el0: bool) -> Result<(), Error> {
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

/// A thread the program started, as the parent's vCPU left it at `hvc #5`.
struct Start {
    slot: u32,
    /// The parent's address space, which the thread runs too.
    ttbr0: u64,
    stack: u64,
    tls: u64,
    regs: [u64; 31],
    elr: u64,
    spsr: u64,
    fpcr: u64,
    fpsr: u64,
    /// The parent's SIMD registers, which a thread starts with, as on Linux.
    simd: [[u8; 16]; 32],
}

struct Paused {
    reader: State,
    waits: Vec<Parked>,
    registers: Vec<State>,
}

enum ThreadStart {
    New(Box<Start>),
    Saved(Box<Worker>, std::sync::mpsc::Receiver<()>),
}

/// Starts the thread `t` on a kept vCPU, or on a new one when none waits. Gives 0 once
/// it runs, or `-EAGAIN` when no vCPU could be had.
fn start_thread(t: ThreadStart, shared: &Shared<'_, '_, '_, '_>) -> i64 {
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let jobs = shared.jobs.clone();
    jobs.begin();
    let ended = JobEnd(jobs);
    let shared_at = shared as *const Shared<'_, '_, '_, '_> as usize;
    // A kept vCPU's thread ran other worlds before: it takes this world's class (ADR 77cj).
    let class = crate::qos::current();
    let job = move |v: &mut Vcpu| {
        let _ended = ended;
        // SAFETY: `step` waits for every job of its world to end (`Jobs::wait_none`) before the
        // world's `Shared` goes, and `_ended` is dropped after this closure's last use of it.
        let shared = unsafe { &*(shared_at as *const Shared<'_, '_, '_, '_>) };
        // SAFETY: the kept vCPU belongs to this host thread, which runs it alone.
        unsafe {
            let (slot, registers) = match &t {
                ThreadStart::New(t) => (
                    t.slot,
                    thread_registers(v.id, t, shared.sctlr, shared.counter_el0),
                ),
                ThreadStart::Saved(worker, _) => (
                    worker.state.slot,
                    restore(v.id, &worker.state, shared.sctlr),
                ),
            };
            if crate::qos::set(class).is_err()
                || registers.is_err()
                || !shared.crew.join(slot, v.id)
            {
                let _ = tx.send(false);
                return;
            }
            let _ = tx.send(true);
            let left = if let ThreadStart::Saved(worker, gate) = t {
                let end = if gate.recv().is_ok() {
                    shared.crew.resume_saved(slot)
                } else {
                    WaitEnd::Ended
                };
                let answer = match end {
                    WaitEnd::Woken => Some(0),
                    WaitEnd::TimedOut if worker.wait.mask == 0 => Some(0),
                    WaitEnd::TimedOut => Some(-ETIMEDOUT),
                    WaitEnd::Interrupted => Some(-EINTR),
                    WaitEnd::Changed => Some(-EAGAIN),
                    WaitEnd::Unmapped => Some(-EFAULT),
                    WaitEnd::Ended => None,
                };
                match answer {
                    None => Ok(Leave::Stopped),
                    Some(n) => hv("hv_vcpu_set_reg", hv_vcpu_set_reg(v.id, X0, n as u64))
                        .and_then(|_| serve(v.id, slot, v.exit, shared)),
                }
            } else {
                serve(v.id, slot, v.exit, shared)
            };
            shared.crew.leave(slot);
            finish(shared, left);
        }
    };
    match shared.spares.run(Box::new(job)) {
        Ok(()) if rx.recv() == Ok(true) => 0,
        _ => -EAGAIN,
    }
}

/// The registers a new thread starts with: the parent's, with `x0` zero, its own stack and thread
/// pointer, and its sentry stack and slot. It starts in the program, where the parent's call
/// returns.
unsafe fn thread_registers(
    vcpu: u64,
    t: &Start,
    sctlr: u64,
    counter_el0: bool,
) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU, on this thread.
    unsafe {
        set_system(vcpu, sctlr, counter_el0)?;
        sys(vcpu, TTBR0_EL1, t.ttbr0)?;
        sys(vcpu, SP_EL1, layout::thread_stack_top(t.slot))?;
        sys(vcpu, TPIDR_EL1, u64::from(t.slot))?;
        sys(vcpu, SP_EL0, t.stack)?;
        sys(vcpu, TPIDR_EL0, t.tls)?;
        for (r, &v) in (X0..=X30).zip(t.regs.iter()) {
            hv(
                "hv_vcpu_set_reg",
                hv_vcpu_set_reg(vcpu, r, if r == X0 { 0 } else { v }),
            )?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPCR, t.fpcr))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, FPSR, t.fpsr))?;
        for (q, v) in (0u32..).zip(t.simd.iter()) {
            set_simd(vcpu, q, v)?;
        }
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, PC, t.elr))?;
        hv("hv_vcpu_set_reg", hv_vcpu_set_reg(vcpu, CPSR, t.spsr))
    }
}

/// Whether `addr` is a wait word of the sentry's block, which every address space shares.
fn is_wait_word(addr: u64) -> bool {
    (layout::WAIT_WORDS..layout::WAIT_WORDS_END).contains(&addr)
}

/// The key of a futex at `addr` for a vCPU whose `TTBR0_EL1` is `ttbr0`: the address with its
/// space's ASID, so two processes that wait on the same address of their own memory do not meet
///. A wait word of the sentry's block is the same word in every space.
fn futex_key(addr: u64, ttbr0: u64) -> u64 {
    if is_wait_word(addr) {
        addr
    } else {
        addr | (ttbr0 & layout::ASID_MASK)
    }
}

/// The word a wait the sentry asked for compares: a wait word in the sentry's block, which the
/// program cannot write, or a word of the program's memory, read through the
/// tables of the space `ttbr0` names.
fn wait_word(region: &Region, image: &[u8], ttbr0: u64, addr: u64) -> Option<u32> {
    if !is_wait_word(addr) {
        return program_word(region, image, ttbr0, addr);
    }
    if !addr.is_multiple_of(4) {
        return None;
    }
    let at = (addr - layout::REGION_BASE) as usize;
    // SAFETY: the word lies in the sentry's block, which the host maps for the whole run, and is
    // aligned; the sentry writes it meanwhile, so it is read as an atomic.
    let word = unsafe { &*(region.block.ptr.add(at) as *const std::sync::atomic::AtomicU32) };
    Some(word.load(Ordering::SeqCst))
}

/// The 32-bit word of the program's memory at `addr`, read through the tables, or `None` when it
/// is not backed program memory.
fn program_word(region: &Region, image: &[u8], ttbr0: u64, addr: u64) -> Option<u32> {
    if !addr.is_multiple_of(4) {
        return None;
    }
    let (source, at, _) = layout::translate(&guest(region, image), ttbr0, addr, false)?;
    let at = at as usize;
    if source == layout::Source::Image {
        // The image is read-only for the whole run: a plain read.
        return Some(u32::from_le_bytes(image.get(at..at + 4)?.try_into().ok()?));
    }
    if at + 4 > region.pool.len {
        return None;
    }
    // SAFETY: the word lies in the pool and is aligned; another vCPU may write it meanwhile, so it
    // is read as an atomic.
    let word = unsafe { &*(region.pool.ptr.add(at) as *const std::sync::atomic::AtomicU32) };
    Some(word.load(Ordering::SeqCst))
}

/// Enable software stepping at EL0 only. EL1 masks debug exceptions and owns the sentry lock.
fn step_user(vcpu: u64) -> Result<(), Error> {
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

/// Runs one vCPU of the world until its thread ends, the world ends, or a fault.
unsafe fn serve(
    vcpu: u64,
    slot: u32,
    exit: *const ExitInfo,
    shared: &Shared<'_, '_, '_, '_>,
) -> Result<Leave, Error> {
    let region = shared.region;
    let image = shared.image();
    let (remap, probe) = (shared.remap, shared.probe);
    let set_x0 = |v: u64| -> Result<(), Error> {
        // SAFETY: the caller's vCPU, stopped on this thread.
        hv("hv_vcpu_set_reg", unsafe { hv_vcpu_set_reg(vcpu, X0, v) })
    };
    // The vCPU's own writes, remapped in batches.
    let mut batch = TouchedBatch::default();
    // SAFETY: only the owner changes debug state, including on a reused vCPU.
    unsafe {
        sys(vcpu, MDSCR_EL1, 0)?;
    }
    let mut stepping = false;
    // HVF clears the virtual level on each exit. Reassert it until the vector acknowledges it.
    let mut irq = false;
    let left = 'run: loop {
        if shared.crew.ending() {
            break Ok(Leave::Stopped);
        }
        // A thread whose process ended leaves when it runs the program, never inside the sentry,
        // which may hold the sentry's lock; there it is stopped again later.
        // SAFETY: the caller's vCPU, stopped on this thread.
        if shared.crew.stopped(slot) && unsafe { get(vcpu, CPSR) } & 0xf == 0 {
            break Ok(Leave::Thread);
        }
        // In a deterministic world, a thread runs only in its turn.
        shared.crew.take_turn(slot);
        if shared.crew.ending() {
            break Ok(Leave::Stopped);
        }
        let contended = shared.quantum.is_some() && shared.crew.contended(slot);
        if stepping != contended {
            // SAFETY: this vCPU is stopped on its owner thread.
            unsafe { sys(vcpu, MDSCR_EL1, u64::from(contended))? };
            stepping = contended;
        }
        if stepping {
            step_user(vcpu)?;
        }
        irq |= shared.crew.take_irq(slot);
        if irq {
            set_irq(vcpu, true)?;
        }
        if let Some(samples) = &shared.samples {
            samples.enter(slot);
        }
        // SAFETY: the caller's vCPU, on this thread; the exit information is read after the run.
        let ran = hv("hv_vcpu_run", unsafe { hv_vcpu_run(vcpu) });
        // Discard a real stopped vCPU's exit as if the framework had returned an error.
        #[cfg(test)]
        let ran = ran.and_then(|()| recovery::check(&recovery::RUN, "hv_vcpu_run"));
        if let Some(samples) = &shared.samples {
            samples.leave(slot);
        }
        ran?;
        let previous = shared.exits.fetch_add(1, Ordering::Relaxed);
        if let Some(mark) = shared.clone_probe.filter(|_| previous == 0) {
            mark("exit");
        }
        // SAFETY: Hypervisor.framework keeps the exit information valid for the vCPU's life.
        let info = unsafe { &*exit };
        if info.reason == EXIT_CANCELED {
            // A stop the sampler asked for is a sample: where the vCPU was.
            if let Some(samples) = shared.samples.as_ref().filter(|s| s.take_asked(slot)) {
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (pc, cpsr) = unsafe { (get(vcpu, PC), get(vcpu, CPSR)) };
                let el = ((cpsr >> 2) & 3) as u8;
                if let Some(leaf) = &shared.sample_callers {
                    if el == 1 && leaf.contains(&pc) {
                        // SAFETY: this vCPU is stopped on the owning thread.
                        let link = unsafe { get(vcpu, X30) };
                        if let Some(caller) = link.checked_sub(4) {
                            samples.record(caller, el);
                        }
                    }
                } else {
                    samples.record(pc, el);
                }
            }
            continue;
        }
        let ec = info.syndrome >> EC_SHIFT;
        if info.reason != EXIT_EXCEPTION || ec != EC_HVC64 {
            let syndrome = if info.reason != EXIT_EXCEPTION {
                info.reason as u64
            } else {
                info.syndrome
            };
            break Err(Error::GuestFault {
                syndrome,
                far: info.virtual_address,
            });
        }
        // SAFETY: the caller's vCPU, stopped on this thread.
        let reg = |r: u32| unsafe { get(vcpu, r) };
        let imm = info.syndrome & 0xffff;
        if imm == 9
            && let Some(quantum) = shared.quantum
        {
            if shared.crew.stopped(slot) {
                break Ok(Leave::Thread);
            }
            shared.crew.stepped(slot, quantum.get());
            continue;
        }
        match imm {
            8 => {
                // Only the EL0 IRQ vector acknowledges the level, even if a run ended in EL1.
                irq = false;
                continue;
            }
            3 => {
                // The sentry gives a block of the arena back to the host.
                let fresh = reg(2) == 1;
                give_back(region, reg(0), reg(1), fresh)?;
                set_x0(u64::from(fresh))?;
                continue;
            }
            4 => {
                // The layer asks for a spill. A world without a layer cannot ask.
                let mut layer = shared.layer.lock().expect("the layer lock");
                let Some(layer) = layer.as_deref_mut() else {
                    break Err(Error::GuestFault {
                        syndrome: info.syndrome,
                        far: 0,
                    });
                };
                if let Some(probe) = probe {
                    probe("before-spill", crate::footprint::process_footprint());
                }
                let n = layer.spill(reg(0), reg(1))?;
                if let Some(probe) = probe {
                    probe("spilled", crate::footprint::process_footprint());
                }
                shared.spilled_bytes.fetch_add(n, Ordering::Relaxed);
                shared.spills.fetch_add(1, Ordering::Relaxed);
                set_x0(0)?;
                continue;
            }
            5 => {
                if shared.journal.is_some() {
                    return Err(Error::Host {
                        call: "boundary log requires one thread",
                    });
                }
                // A thread to start: the parent's registers are in the slot's frame.
                let new_slot = reg(0) as u32;
                if new_slot == 0 || new_slot as usize >= poet_vm_linux::MAX_THREADS {
                    set_x0((-EINVAL) as u64)?;
                    continue;
                }
                let at = (CLONE_FRAMES - REGION_BASE) as usize + new_slot as usize * 256;
                let frame = &region.block.bytes()[at..at + 31 * 8];
                let mut regs = [0u64; 31];
                for (i, r) in regs.iter_mut().enumerate() {
                    *r = u64::from_le_bytes(
                        frame[i * 8..i * 8 + 8]
                            .try_into()
                            .expect("an 8-byte slice is a [u8; 8]"),
                    );
                }
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (elr, spsr, ttbr0, tls) = unsafe {
                    (
                        get_sys(vcpu, ELR_EL1),
                        get_sys(vcpu, SPSR_EL1),
                        get_sys(vcpu, TTBR0_EL1),
                        if reg(3) != 0 {
                            reg(2)
                        } else {
                            get_sys(vcpu, TPIDR_EL0)
                        },
                    )
                };
                let mut simd = [[0u8; 16]; 32];
                for (q, v) in (0u32..).zip(simd.iter_mut()) {
                    // SAFETY: the caller's vCPU, stopped on this thread.
                    *v = unsafe { get_simd(vcpu, q) }?;
                }
                // A forked process runs the copy of the parent's space that the sentry made
                //: its table must be one of the tables' range, with the ASID the
                // sentry names; the host trusts nothing else.
                let ttbr0 = match reg(4) {
                    0 => ttbr0,
                    forked => {
                        if !layout::is_space(forked) {
                            set_x0((-EINVAL) as u64)?;
                            continue;
                        }
                        forked
                    }
                };
                let t = Start {
                    simd,
                    slot: new_slot,
                    ttbr0,
                    stack: reg(1),
                    tls,
                    regs,
                    elr,
                    spsr,
                    fpcr: reg(FPCR),
                    fpsr: reg(FPSR),
                };
                set_x0(start_thread(ThreadStart::New(Box::new(t)), shared) as u64)?;
                continue;
            }
            7 => {
                // A link call of the sentry (ADR nz4h): answered at once, or a wait that also
                // watches the host's streams.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
                let image = shared.image();
                let args = [reg(1), reg(2), reg(3), reg(4), reg(5)];
                let program = Program {
                    region,
                    image,
                    ttbr0,
                };
                let request = if let Some(journal) = shared.journal {
                    let request = crate::journal::Request::read(reg(0), args, &program)?;
                    if let Some(answer) = journal
                        .lock()
                        .expect("the journal lock")
                        .answer(&request, &program)?
                    {
                        set_x0(answer as u64)?;
                        continue;
                    }
                    Some(request)
                } else {
                    None
                };
                let answer: i64 = if reg(0) == poet_vm_linux::link::op::WAIT {
                    let _interval = shared.waits.map(|t| t.enter(Cause::Link));
                    let watched = shared.links.watched(args[0], args[1]);
                    let timeout = match args[4] {
                        u64::MAX => None,
                        ns => Some(std::time::Duration::from_nanos(ns)),
                    };
                    let addr = args[2];
                    let key = futex_key(addr, ttbr0);
                    let word = || wait_word(region, image, ttbr0, addr);
                    let end = match shared.links.waker(slot) {
                        Some(waker) => shared.crew.wait_with(
                            slot,
                            key,
                            args[3] as u32,
                            u32::MAX,
                            timeout,
                            word,
                            waker.clone(),
                            |left| crate::links::Links::sleep(&watched, &waker, left),
                        ),
                        None => {
                            shared
                                .crew
                                .wait(slot, key, args[3] as u32, u32::MAX, timeout, word)
                        }
                    };
                    match end {
                        WaitEnd::Woken => 0,
                        WaitEnd::Changed => -EAGAIN,
                        WaitEnd::TimedOut => -ETIMEDOUT,
                        WaitEnd::Unmapped => -EFAULT,
                        WaitEnd::Ended => break 'run Ok(Leave::Stopped),
                        WaitEnd::Interrupted => -EINTR,
                    }
                } else {
                    shared.links.call(reg(0), args, &program)
                };
                if let (Some(journal), Some(request)) = (shared.journal, request) {
                    journal
                        .lock()
                        .expect("the journal lock")
                        .record(request, answer, &program)?;
                }
                set_x0(answer as u64)?;
                continue;
            }
            6 => {
                // A call about this thread, made without the sentry's lock.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
                let answer: i64 = match reg(0) {
                    0 => {
                        let timeout = match reg(4) {
                            u64::MAX => None,
                            ns => Some(std::time::Duration::from_nanos(ns)),
                        };
                        let addr = reg(1);
                        let key = futex_key(addr, ttbr0);
                        let _interval = shared.waits.map(|t| {
                            let lock = layout::WAIT_WORDS + 4 * poet_vm_linux::LOCK_WORD as u64;
                            t.enter(if addr == lock {
                                Cause::Lock
                            } else {
                                Cause::Unknown
                            })
                        });
                        match shared.crew.wait(
                            slot,
                            key,
                            reg(2) as u32,
                            reg(3) as u32,
                            timeout,
                            || wait_word(region, shared.image(), ttbr0, addr),
                        ) {
                            WaitEnd::Woken => 0,
                            WaitEnd::Changed => -EAGAIN,
                            WaitEnd::TimedOut => -ETIMEDOUT,
                            WaitEnd::Unmapped => -EFAULT,
                            WaitEnd::Ended => break 'run Ok(Leave::Stopped),
                            WaitEnd::Interrupted => -EINTR,
                        }
                    }
                    1 => i64::from(shared.crew.wake(
                        futex_key(reg(1), ttbr0),
                        reg(2) as u32,
                        reg(3) as u32,
                    )),
                    2 => match shared
                        .crew
                        .sleep(slot, std::time::Duration::from_nanos(reg(1)))
                    {
                        SleepEnd::Done => 0,
                        SleepEnd::Interrupted => -EINTR,
                        SleepEnd::Ended => break 'run Ok(Leave::Stopped),
                    },
                    3 => {
                        // The thread's end: one waiter on its cleared ID word is woken (a join).
                        if reg(2) != 0 {
                            shared.crew.wake(futex_key(reg(2), ttbr0), 1, u32::MAX);
                        }
                        break 'run Ok(Leave::Thread);
                    }
                    4 => {
                        // The other threads of a process that ended, a bit each by slot, are
                        // stopped; the answer comes once none runs.
                        shared
                            .crew
                            .stop_slots(reg(1) & !(1u64 << slot), STOP_EVERY, stop);
                        0
                    }
                    5 => {
                        // A signal was sent to the thread in this slot: its wait ends.
                        shared.crew.interrupt(reg(1) as u32);
                        shared.crew.request_irq(Some(reg(1) as u32), stop);
                        0
                    }
                    _ => {
                        break 'run Err(Error::GuestFault {
                            syndrome: info.syndrome,
                            far: 0,
                        });
                    }
                };
                set_x0(answer as u64)?;
                continue;
            }
            0 => {}
            _ => {
                // 1: the program faulted, and ESR_EL1 holds its syndrome; 2: the sentry met
                // something it did not expect.
                // SAFETY: the caller's vCPU, stopped on this thread.
                let (far, esr) = unsafe { (get_sys(vcpu, FAR_EL1), get_sys(vcpu, ESR_EL1)) };
                let syndrome = if imm == 1 { esr } else { info.syndrome };
                if let Some(limit) = out_of_memory(region) {
                    break Err(Error::OutOfMemory { limit });
                }
                break Err(Error::GuestFault { syndrome, far });
            }
        }
        let call = reg(8);
        let args = [reg(0), reg(1), reg(2), reg(3), reg(4), reg(5)];
        // The program's memory is read through the tables of the caller's space.
        // SAFETY: the caller's vCPU, stopped on this thread.
        let ttbr0 = unsafe { get_sys(vcpu, TTBR0_EL1) };
        match call {
            nr::WRITE => {
                // The sentry's ordinary write: the fallback, or a write the ring does not carry. A
                // burst that starts here wakes the ring's thread.
                if let Some(r) = shared
                    .responder
                    .lock()
                    .expect("the responder lock")
                    .as_mut()
                {
                    r.fallback();
                }
                // The sentry forwards only descriptors 1 and 2. The buffer is checked here too: it
                // must be the program's backed memory.
                let (buf, len) = (args[1], args[2]);
                let pieces = program_pieces(region, image, ttbr0, buf, len, false)?;
                if let Some(probe) = probe {
                    probe("before-read", crate::footprint::process_footprint());
                }
                let guest = guest(region, image);
                let mut sink = shared.out.lock().expect("the output lock");
                let first = sink.is_empty() && len != 0;
                for &piece in &pieces {
                    sink.extend_from_slice(guest.bytes(piece));
                }
                drop(sink);
                if let Some(mark) = shared.clone_probe.filter(|_| first) {
                    mark("output");
                }
                if let Some(probe) = probe {
                    probe("read", crate::footprint::process_footprint());
                }
                if remap {
                    // The image is the host's file, not memory the world charged.
                    for p in pieces.iter().filter(|p| p.source == layout::Source::Pool) {
                        if let Some(span) = batch.touch(p.at, p.len, region.pool.len) {
                            remap_span(region.pool.ptr, region.pool.len, span)?;
                        }
                    }
                }
                if let Some(probe) = probe {
                    probe("remapped", crate::footprint::process_footprint());
                }
                set_x0(len)?;
            }
            nr::GETRANDOM => {
                // The host's random bytes, into the program's memory.
                let (buf, len) = (args[0], args[1].min(256 << 10));
                let mut bytes = vec![0u8; len as usize];
                match &shared.random {
                    Some(seeded) => seeded.lock().expect("the seeded lock").fill(&mut bytes),
                    None => getrandom(&mut bytes)?,
                }
                let mut done = 0usize;
                for layout::Piece { at, len: n, .. } in
                    program_pieces(region, image, ttbr0, buf, len, true)?
                {
                    // SAFETY: `[at, at + n)` lies in the pool, the buffer the stopped vCPU named,
                    // and no reference to it is live.
                    unsafe {
                        std::ptr::copy_nonoverlapping(
                            bytes.as_ptr().add(done),
                            region.pool.ptr.add(at),
                            n,
                        );
                    }
                    done += n;
                }
                set_x0(len)?;
            }
            nr::WRITEV => {
                // A gathered write to descriptor 1 or 2: each piece in turn, as one write
                //. The sentry forwards only those two descriptors.
                let (iov, count) = (args[1], args[2]);
                if count > 1024 {
                    set_x0((-EINVAL) as u64)?;
                    continue;
                }
                let table = program_read(region, image, ttbr0, iov, count * 16)?;
                let mut total = 0u64;
                let mut pieces = Vec::with_capacity(count as usize);
                for i in 0..count as usize {
                    let word = |n: usize| {
                        let at = i * 16 + n;
                        u64::from_le_bytes(
                            table[at..at + 8]
                                .try_into()
                                .expect("an 8-byte slice is a [u8; 8]"),
                        )
                    };
                    let (base, len) = (word(0), word(8));
                    pieces.extend(program_pieces(region, image, ttbr0, base, len, false)?);
                    total += len;
                }
                let guest = guest(region, image);
                let mut sink = shared.out.lock().expect("the output lock");
                let first = sink.is_empty() && total != 0;
                for piece in pieces {
                    sink.extend_from_slice(guest.bytes(piece));
                }
                drop(sink);
                if let Some(mark) = shared.clone_probe.filter(|_| first) {
                    mark("output");
                }
                set_x0(total)?;
            }
            nr::READ => {
                // The sentry forwards only reads of standard input, at most `INPUT_READ` bytes,
                // into a buffer it backed.
                let mut input = shared.input.lock().expect("the input lock");
                if input.pause && input.at >= input.bytes.len() {
                    let _interval = shared.waits.map(|t| t.enter(Cause::Input));
                    drop(input);
                    // SAFETY: the caller's vCPU, stopped on this thread.
                    let mut state = unsafe { capture(vcpu, slot) }?;
                    if let Some(random) = &shared.random {
                        let position = random.lock().expect("the seeded lock").0;
                        state.deterministic = Some((
                            position,
                            shared.crew.turn_time().expect("deterministic turns"),
                        ));
                    }
                    let mut paused = shared.paused.lock().expect("the pause lock");
                    let waits = if shared.crew.running().len() == 1 {
                        Vec::new()
                    } else {
                        shared.crew.freeze(slot).ok_or(Error::SnapshotRefused {
                            reason: "another thread runs where the program waits",
                        })?
                    };
                    *paused = Some(Paused {
                        reader: state,
                        waits,
                        registers: Vec::new(),
                    });
                    break Ok(Leave::Group(0));
                }
                let n = answer_input(region, image, ttbr0, args[1], args[2], &mut input)?;
                set_x0(n)?;
            }
            nr::EXIT_GROUP => break Ok(Leave::Group(args[0] as i32)),
            other => break Err(Error::UnknownCall { nr: other }),
        }
    };
    if matches!(left, Ok(Leave::Stopped)) {
        let mut paused = shared.paused.lock().expect("the pause lock");
        if let Some(p) = paused
            .as_mut()
            .filter(|p| p.waits.iter().any(|w| w.slot == slot))
        {
            // SAFETY: only this thread owns its stopped vCPU.
            p.registers.push(unsafe { capture(vcpu, slot) }?);
        }
    }
    if remap && let Some(span) = batch.take() {
        remap_span(region.pool.ptr, region.pool.len, span)?;
    }
    left
}

/// The pool's pieces of `[addr, addr + len)`, which must be the program's backed memory: a buffer
/// the program names is checked by the host too, through the tables.
fn program_pieces(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    addr: u64,
    len: u64,
    write: bool,
) -> Result<Vec<layout::Piece>, Error> {
    layout::pieces(&guest(region, image), ttbr0, addr, len, write).ok_or(Error::GuestFault {
        syndrome: 0,
        far: addr,
    })
}

/// The program's memory as a link call reads and writes it.
struct Program<'r> {
    region: &'r Region,
    image: &'r [u8],
    ttbr0: u64,
}

impl crate::links::ProgramMemory for Program<'_> {
    fn read(&self, addr: u64, len: u64) -> Option<Vec<u8>> {
        program_read(self.region, self.image, self.ttbr0, addr, len).ok()
    }

    fn places(&self, addr: u64, len: u64) -> Option<Vec<(*mut u8, usize)>> {
        let pieces = layout::pieces(&guest(self.region, self.image), self.ttbr0, addr, len, true)?;
        Some(
            pieces
                .into_iter()
                // SAFETY: a writable piece lies in the pool, `len` bytes from `at`.
                .map(|p| (unsafe { self.region.pool.ptr.add(p.at) }, p.len))
                .collect(),
        )
    }
}

/// A copy of the program's `len` bytes at `addr`.
fn program_read(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    addr: u64,
    len: u64,
) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(len as usize);
    let guest = guest(region, image);
    for piece in program_pieces(region, image, ttbr0, addr, len, false)? {
        out.extend_from_slice(guest.bytes(piece));
    }
    Ok(out)
}

/// Copies the next bytes of the world's input, at most `len`, into the program's buffer at `buf`,
/// which the sentry backed; gives how many, 0 at the input's end.
fn answer_input(
    region: &Region,
    image: &[u8],
    ttbr0: u64,
    buf: u64,
    len: u64,
    input: &mut Input,
) -> Result<u64, Error> {
    let n = (input.bytes.len() - input.at).min(len as usize);
    let mut done = 0usize;
    for layout::Piece { at, len: k, .. } in
        program_pieces(region, image, ttbr0, buf, n as u64, true)?
    {
        // SAFETY: `[at, at + k)` lies in the pool, the buffer the stopped vCPU named, and no
        // reference to it is live; the source holds `n` bytes from `input.at`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                input.bytes.as_ptr().add(input.at + done),
                region.pool.ptr.add(at),
                k,
            );
        }
        done += k;
    }
    input.at += n;
    Ok(n as u64)
}

/// The system registers a snapshot keeps, in the order of [`State::sys`].
const KEPT_SYS: [u16; snapshot::SYS] = [
    SP_EL0, SP_EL1, ELR_EL1, SPSR_EL1, TTBR0_EL1, TPIDR_EL0, TPIDR_EL1,
];

/// The registers of `vcpu`, stopped at a forwarded call in thread slot `slot`: what a clone
/// starts from. The fields of the world are left for the caller.
unsafe fn capture(vcpu: u64, slot: u32) -> Result<State, Error> {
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
unsafe fn restore(vcpu: u64, state: &State, sctlr: u64) -> Result<(), Error> {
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

/// The memories the host reads the program's memory from: the region's and the image.
fn guest<'a>(region: &'a Region, image: &'a [u8]) -> layout::Guest<'a> {
    layout::Guest {
        block: region.block.bytes(),
        pool: region.pool.bytes(),
        image,
    }
}

unsafe fn sys(vcpu: u64, reg: u16, value: u64) -> Result<(), Error> {
    // SAFETY: the caller owns the vCPU.
    hv("hv_vcpu_set_sys_reg", unsafe {
        hv_vcpu_set_sys_reg(vcpu, reg, value)
    })
}

unsafe fn get_sys(vcpu: u64, reg: u16) -> u64 {
    let mut v = 0;
    // SAFETY: the caller owns the vCPU.
    unsafe { hv_vcpu_get_sys_reg(vcpu, reg, &mut v) };
    v
}

unsafe fn get(vcpu: u64, reg: u32) -> u64 {
    let mut v = 0;
    // SAFETY: the caller owns the vCPU.
    unsafe { hv_vcpu_get_reg(vcpu, reg, &mut v) };
    v
}

#[cfg(test)]
mod recovery {
    use super::*;
    use std::sync::atomic::AtomicBool;

    // This test owns the process's only VM. A vCPU may use another host thread.
    pub(super) static MAP: AtomicBool = AtomicBool::new(false);
    pub(super) static RUN: AtomicBool = AtomicBool::new(false);
    const INJECTED: i32 = -1;

    pub(super) fn check(armed: &AtomicBool, call: &'static str) -> Result<(), Error> {
        if armed.swap(false, Ordering::Relaxed) {
            return hv(call, INJECTED);
        }
        Ok(())
    }

    #[test]
    fn a_kept_platform_recovers_from_image_map_and_vcpu_run_errors() {
        let dir = std::env::temp_dir().join(format!("bj-recovery-{}", std::process::id()));
        std::fs::create_dir(&dir).expect("scratch");
        let world = |name: &str| {
            let mut tree = poet_vm_testkit::image::FakeTree::new();
            tree.file(b"message", name.as_bytes());
            let path = dir.join(name);
            std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("image");
            World::new(poet_vm_testkit::CAT.to_vec())
                .args(vec![b"cat".to_vec(), b"/message".to_vec()])
                .image(path)
        };
        let first = world("first");
        let second = world("second");
        let mut platform = HvfPlatform::new().expect("hypervisor");
        let read = |platform: &mut HvfPlatform, world: &World, expected: &[u8]| {
            let out = platform.run(world).expect("run");
            assert_eq!(out.status, 0);
            assert_eq!(out.output, expected);
        };
        read(&mut platform, &first, b"first");
        MAP.store(true, Ordering::Relaxed);
        assert!(matches!(
            platform.run(&second),
            Err(Error::Hypervisor {
                call: "hv_vm_map",
                code: INJECTED
            })
        ));
        assert!(platform.image.is_none());
        read(&mut platform, &second, b"second");
        RUN.store(true, Ordering::Relaxed);
        assert!(matches!(
            platform.run(&second),
            Err(Error::Hypervisor {
                call: "hv_vcpu_run",
                code: INJECTED
            })
        ));
        read(&mut platform, &second, b"second");
        read(&mut platform, &first, b"first");
        drop(platform);
        std::fs::remove_dir_all(dir).expect("scratch removed");
    }
}

#[cfg(test)]
mod clear_tests {
    use super::*;

    /// A world is told of the host's CPUs, at most `WORLD_CPUS`, and at least one.
    #[test]
    fn a_world_is_told_of_at_most_world_cpus() {
        let n = world_cpus();
        assert!((1..=WORLD_CPUS).contains(&n), "{n}");
        assert_eq!(n, host_cpus().min(WORLD_CPUS));
    }

    /// A clear zeroes the sentry's block and every pool block
    /// the dirty set names, and leaves a block the world did not use alone.
    #[test]
    fn a_clear_zeroes_the_block_and_the_dirty_pool_blocks() {
        let mut region = Region {
            block: Mapping::anonymous(REGION_SIZE as usize).expect("a block"),
            pool: Mapping::anonymous(4 * BLOCK as usize).expect("a pool"),
            from_file: Vec::new(),
            prepared: None,
        };
        region.block.bytes_mut().fill(0xAA);
        let dirty = (DIRTY - REGION_BASE) as usize;
        region.block.bytes_mut()[dirty..dirty + 8].copy_from_slice(&0b0101u64.to_le_bytes());
        // Block 2 is the sentry's own: zeroed page by page where pages hold bytes.
        let sparse = (SPARSE - REGION_BASE) as usize;
        region.block.bytes_mut()[sparse..sparse + 8].copy_from_slice(&0b0100u64.to_le_bytes());
        region.pool.bytes_mut().fill(0x55);
        let region = clear(region).expect("the clear");
        assert!(region.block.bytes().iter().all(|&b| b == 0));
        let pool = region.pool.bytes();
        let block = |i: usize| &pool[i * BLOCK as usize..(i + 1) * BLOCK as usize];
        assert!(block(0).iter().all(|&b| b == 0) && block(2).iter().all(|&b| b == 0));
        assert!(
            block(1).iter().all(|&b| b == 0x55),
            "a block the world did not use"
        );
        assert_eq!(
            dirty_blocks(&[0u8; REGION_SIZE as usize], 4),
            Vec::<u64>::new()
        );
        let mut set = vec![0u8; REGION_SIZE as usize];
        set[sparse..sparse + 8].copy_from_slice(&0b0100u64.to_le_bytes());
        assert!(is_sparse(&set, 2) && !is_sparse(&set, 0) && !is_sparse(&set, 70));
    }

    #[test]
    fn clearing_eight_or_nine_dirty_blocks_leaves_no_program_bytes() {
        let size = BLOCK as usize;
        for count in [8, 9] {
            let mut region = Region {
                block: Mapping::anonymous(REGION_SIZE as usize).expect("a block"),
                pool: Mapping::anonymous(count * size).expect("a pool"),
                from_file: Vec::new(),
                prepared: None,
            };
            let dirty = (DIRTY - REGION_BASE) as usize;
            region.block.bytes_mut()[dirty..dirty + 8]
                .copy_from_slice(&((1u64 << count) - 1).to_le_bytes());
            for block in region.pool.bytes_mut().chunks_exact_mut(size) {
                block[0] = 1;
                block[size / 2] = 2;
                block[size - 1] = 3;
            }
            let region = clear(region).expect("clear the program blocks");
            assert!(region.pool.bytes().iter().all(|&b| b == 0));
        }
    }

    /// The clear zeroes every page that holds bytes, and does not fault in a page the
    /// world never touched.
    #[test]
    fn a_clear_zeroes_the_held_pages_and_faults_in_no_other() {
        let page = HOST_PAGE as usize;
        let mut map = Mapping::anonymous(256 * page).expect("a mapping");
        for k in [0usize, 5, 127, 128, 255] {
            map.bytes_mut()[k * page + 7] = 0xAA;
        }
        zero_held(map.bytes_mut()).expect("the zeroing");
        assert!(map.bytes().iter().all(|&b| b == 0), "every byte reads zero");
        // A fresh mapping has nothing in memory, and zeroing it brings nothing in.
        let mut fresh = Mapping::anonymous(64 * page).expect("a mapping");
        zero_held(fresh.bytes_mut()).expect("the zeroing");
        let mut marks = [0u8; 64];
        // SAFETY: the mapping is 64 pages and `marks` holds a byte for each.
        assert_eq!(
            unsafe { mincore(fresh.ptr.cast(), 64 * page, marks.as_mut_ptr()) },
            0
        );
        assert!(marks.iter().all(|&m| m & MINCORE_HELD == 0), "{marks:?}");
    }

    /// A clearing thread that fails is an error the caller sees, with its
    /// own identity, and no panic reaches the caller.
    #[test]
    fn a_failed_clear_is_a_host_error_and_not_a_panic() {
        let handle: JoinHandle<Result<Region, Error>> =
            std::thread::spawn(|| panic!("clear failed"));
        let failed = finish_clear(handle);
        assert!(matches!(failed, Err(Error::Host { call: "clear" })));
    }
}

#[cfg(test)]
mod remap_tests {
    use super::*;

    #[test]
    fn a_range_is_rounded_out_to_host_pages_and_kept_in_the_region() {
        let page = HOST_PAGE as usize;
        assert_eq!(touched_pages(0, 1, 4 * page), Some((0, page)));
        assert_eq!(touched_pages(page - 1, 2, 4 * page), Some((0, 2 * page)));
        assert_eq!(touched_pages(page, page, 4 * page), Some((page, 2 * page)));
        // A range that runs past the region is cut at its end, never past it.
        assert_eq!(
            touched_pages(3 * page, 10 * page, 4 * page),
            Some((3 * page, 4 * page))
        );
    }

    #[test]
    fn an_empty_range_remaps_nothing() {
        assert_eq!(touched_pages(0, 0, 1 << 20), None);
        assert_eq!(touched_pages(1 << 20, 16, 1 << 20), None);
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::*;
    use poet_vm_image::layer::Layer;

    /// Makes a tree of `folders` folders of 100 files each under `work/unpack/go` in a layer of
    /// `capacity`, and moves it to `usr/local/go`, as a toolchain's installer unpacks and places
    /// its tree.
    fn unpack_and_move(
        capacity: Capacity,
        folders: u32,
    ) -> Result<(), poet_vm_image::layer::LayerError> {
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        let bytes = poet_vm_testkit::image::image_of(&tree, 1);
        let image = poet_vm_image::Image::open(&bytes).unwrap();
        let total = poet_vm_image::layer::LayerLayout::new(capacity)
            .unwrap()
            .total as usize;
        let mut mem = vec![0u8; total];
        let mut layer = Layer::new(&mut mem, &image, capacity, LAYER_BUDGET)?;
        for at in [
            &b"work"[..],
            b"work/unpack",
            b"work/unpack/go",
            b"usr",
            b"usr/local",
        ] {
            layer.mkdir(at, 0o755, 0)?;
        }
        for f in 0..folders {
            let folder = format!("work/unpack/go/src/pkg{f:04}");
            if f == 0 {
                layer.mkdir(b"work/unpack/go/src", 0o755, 0)?;
            }
            layer.mkdir(folder.as_bytes(), 0o755, 0)?;
            for n in 0..100 {
                layer.create_file(format!("{folder}/file{n:03}.go").as_bytes(), 0o644, 0)?;
            }
        }
        layer.rename(b"work/unpack/go", b"usr/local/go")
    }

    #[test]
    fn a_worlds_layer_holds_a_toolchains_tree_unpacked_and_moved_into_place() {
        // 24,000 files, as a Go toolchain has more than 16,000 entries: a move gives each a new
        // row, so the rows must hold the tree twice.
        assert_eq!(unpack_and_move(LAYER_CAPACITY, 240), Ok(()));
        let before = Capacity {
            entries: 1 << 15,
            ..LAYER_CAPACITY
        };
        assert_eq!(
            unpack_and_move(before, 240),
            Err(poet_vm_image::layer::LayerError::Full),
            "the rows before held the tree once"
        );
    }
}
