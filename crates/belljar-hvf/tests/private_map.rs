//! Facts of Hypervisor.framework that a clone relies on (ADR jup3's rule: a fact a design
//! relies on has a test). A file mapped privately into the host and into the VM is one memory:
//! a guest write is seen by the host, a host write by the guest even after the guest read the
//! file's page, the file never changes, and the same file mapped again shows its own bytes, not
//! a copy's. A tiny guest at EL1 with its MMU off loads and stores, and stops at `hvc #0`.
//! Runs on macOS on Apple silicon; one VM in this test binary.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::ffi::c_void;
use std::os::fd::AsRawFd;

#[link(name = "Hypervisor", kind = "framework")]
unsafe extern "C" {
    fn hv_vm_create(config: *mut c_void) -> i32;
    fn hv_vm_destroy() -> i32;
    fn hv_vm_map(addr: *mut c_void, ipa: u64, size: usize, flags: u64) -> i32;
    fn hv_vm_unmap(ipa: u64, size: usize) -> i32;
    fn hv_vcpu_create(vcpu: *mut u64, exit: *mut *const c_void, config: *mut c_void) -> i32;
    fn hv_vcpu_destroy(vcpu: u64) -> i32;
    fn hv_vcpu_run(vcpu: u64) -> i32;
    fn hv_vcpu_get_reg(vcpu: u64, reg: u32, value: *mut u64) -> i32;
    fn hv_vcpu_set_reg(vcpu: u64, reg: u32, value: u64) -> i32;
}

unsafe extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
    -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

const PAGE: usize = 16 << 10;
const PROT_RW: i32 = 3;
const MAP_PRIVATE: i32 = 2;
const MAP_FIXED: i32 = 0x10;
const MAP_ANON: i32 = 0x1000;
const RWX: u64 = 7;
const CODE_IPA: u64 = 0;
const DATA_IPA: u64 = 0x1000_0000;
const PC: u32 = 31;
const CPSR: u32 = 34;

/// The guest: x1 holds the data's address. Each step ends at `hvc #0`.
const CODE: [u32; 10] = [
    0xF940_0022, // ldr x2, [x1]          page 0: the guest reads the file's word
    0xD400_0002, // hvc #0
    0xF940_0023, // ldr x3, [x1]          page 0 again, after the host wrote it
    0xD400_0002, // hvc #0
    0xF900_0424, // str x4, [x1, #8]      page 0: the guest writes a word the host reads
    0xD400_0002, // hvc #0
    0xF920_0024, // str x4, [x1, #0x4000] page 1, never touched by the host: the guest writes it
    0xD400_0002, // hvc #0
    0xF940_0025, // ldr x5, [x1]          page 0, after it was mapped again from the file
    0xD400_0002, // hvc #0
];

fn reg(vcpu: u64, r: u32) -> u64 {
    let mut v = 0;
    // SAFETY: the vCPU belongs to this thread.
    assert_eq!(unsafe { hv_vcpu_get_reg(vcpu, r, &mut v) }, 0);
    v
}

fn run(vcpu: u64) {
    // SAFETY: the vCPU belongs to this thread.
    assert_eq!(unsafe { hv_vcpu_run(vcpu) }, 0);
}

fn word(p: *mut u8, at: usize) -> u64 {
    // SAFETY: `p` is a mapping of at least `at + 8` bytes, aligned.
    unsafe { std::ptr::read_volatile(p.add(at) as *const u64) }
}

/// Maps `len` bytes of `file` privately at `at` (or anywhere when null), read-write.
fn map_private(file: &std::fs::File, len: usize, at: *mut u8) -> *mut u8 {
    let flags = MAP_PRIVATE | if at.is_null() { 0 } else { MAP_FIXED };
    // SAFETY: a private mapping of an open file; checked below.
    let p = unsafe { mmap(at.cast(), len, PROT_RW, flags, file.as_raw_fd(), 0) };
    assert_ne!(p as isize, -1, "mmap");
    p.cast()
}

#[test]
fn a_private_file_mapping_is_one_memory_for_host_and_guest_and_the_file_stays() {
    let dir = std::env::temp_dir().join(format!("belljar-private-map-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("snapshot");
    let mut bytes = vec![0u8; 4 * PAGE];
    bytes[..8].copy_from_slice(&0x1111u64.to_le_bytes());
    std::fs::write(&path, &bytes).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    // SAFETY: the calls follow the framework's contract: one VM in this process, the vCPU used on
    // this thread only, and every mapping kept until the VM no longer maps it.
    unsafe {
        assert_eq!(hv_vm_create(std::ptr::null_mut()), 0);
        let code = mmap(
            std::ptr::null_mut(),
            PAGE,
            PROT_RW,
            MAP_PRIVATE | MAP_ANON,
            -1,
            0,
        )
        .cast::<u8>();
        for (i, w) in CODE.iter().enumerate() {
            std::ptr::write(code.add(i * 4) as *mut u32, *w);
        }
        sys_icache_invalidate(code.cast(), PAGE);
        assert_eq!(hv_vm_map(code.cast(), CODE_IPA, PAGE, RWX), 0);
        let data = map_private(&file, 4 * PAGE, std::ptr::null_mut());
        assert_eq!(hv_vm_map(data.cast(), DATA_IPA, 4 * PAGE, RWX), 0);
        let mut vcpu = 0;
        let mut exit = std::ptr::null();
        assert_eq!(
            hv_vcpu_create(&mut vcpu, &mut exit, std::ptr::null_mut()),
            0
        );
        assert_eq!(hv_vcpu_set_reg(vcpu, PC, CODE_IPA), 0);
        assert_eq!(hv_vcpu_set_reg(vcpu, CPSR, 0x3c5), 0);
        assert_eq!(hv_vcpu_set_reg(vcpu, 1, DATA_IPA), 0);
        assert_eq!(hv_vcpu_set_reg(vcpu, 4, 0x4444), 0);

        run(vcpu);
        assert_eq!(reg(vcpu, 2), 0x1111, "the guest reads the file's bytes");

        // The host writes the page the guest has read: a copy on write in the host.
        std::ptr::write_volatile(data as *mut u64, 0x9999);
        run(vcpu);
        assert_eq!(
            reg(vcpu, 3),
            0x9999,
            "the guest sees the host's write, not the file's page"
        );

        run(vcpu);
        assert_eq!(word(data, 8), 0x4444, "the host sees the guest's write");
        run(vcpu);
        assert_eq!(
            word(data, PAGE),
            0x4444,
            "the host sees a guest write to a page it never touched"
        );
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "the file never changes"
        );

        // The range leaves the VM, is mapped again from the file, and comes back: a new clone.
        assert_eq!(hv_vm_unmap(DATA_IPA, 4 * PAGE), 0);
        let again = map_private(&file, 4 * PAGE, data);
        assert_eq!(again, data);
        assert_eq!(hv_vm_map(data.cast(), DATA_IPA, 4 * PAGE, RWX), 0);
        run(vcpu);
        assert_eq!(
            reg(vcpu, 5),
            0x1111,
            "a range mapped again shows the file, not the last copy's pages"
        );
        assert_eq!(word(data, PAGE), 0, "nor the guest's last write");

        hv_vcpu_destroy(vcpu);
        hv_vm_unmap(DATA_IPA, 4 * PAGE);
        hv_vm_unmap(CODE_IPA, PAGE);
        munmap(data.cast(), 4 * PAGE);
        munmap(code.cast(), PAGE);
        hv_vm_destroy();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
