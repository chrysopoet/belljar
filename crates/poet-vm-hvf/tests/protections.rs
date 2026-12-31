//! Hardware enforcement of guest memory page protections (`PROT_READ`, `PROT_WRITE`, `PROT_EXEC`,
//! `PROT_NONE`, ELF segment flags, `mprotect`) and stack/thread guard pages on Apple silicon.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use poet_vm::{Error, Platform, World};
use poet_vm_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-protections-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn run_case(
    platform: &mut HvfPlatform,
    image: &PathBuf,
    mode: &str,
) -> Result<poet_vm::Outcome, Error> {
    let world = World::new(poet_vm_testkit::PROTECTIONS.to_vec())
        .image(image)
        .args(vec![b"protections".to_vec(), mode.as_bytes().to_vec()]);
    platform.run(&world)
}

#[test]
fn memory_page_protections_and_guard_pages_are_enforced() {
    let _turn = turn();
    let img = image();
    let mut platform = HvfPlatform::new().expect("the platform");

    // 1. W^X JIT transition (RW -> RX) runs generated code cleanly.
    let jit = run_case(&mut platform, &img, "wx_jit_ok").expect("wx_jit_ok runs");
    assert_eq!(jit.status, 0, "wx_jit_ok status");
    assert_eq!(jit.output, b"jit=42\n", "wx_jit_ok output");

    // 2. Syscall reads/writes into PROT_READ, .rodata, and PROT_NONE return -EFAULT cleanly,
    //    and mprotect(PROT_NONE -> PROT_READ|PROT_WRITE) preserves backing bytes.
    let efault = run_case(&mut platform, &img, "syscall_efault").expect("syscall_efault runs");
    assert_eq!(
        efault.status, 0,
        "syscall_efault failed at step {}",
        efault.status
    );
    assert_eq!(efault.output, b"efault ok\n", "syscall_efault output");

    // 3. Every protection violation and guard page touch triggers a hardware GuestFault.
    for mode in [
        "ro_anon",
        "ro_data",
        "nx_heap",
        "nx_stack",
        "wx_jit_ro",
        "guard_page",
        "thread_guard",
        "main_stack_overflow",
    ] {
        let res = run_case(&mut platform, &img, mode);
        assert!(
            matches!(res, Err(Error::GuestFault { .. })),
            "expected GuestFault for {mode}, got {res:?}"
        );
    }

    // 4. Platform remains healthy and executes clean worlds afterwards.
    let after = run_case(&mut platform, &img, "wx_jit_ok").expect("post-fault world runs");
    assert_eq!(after.status, 0);
    assert_eq!(after.output, b"jit=42\n");
}
