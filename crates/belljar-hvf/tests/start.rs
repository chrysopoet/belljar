//! What a program starts with on the hypervisor: every register clear, whatever an
//! earlier world on the same platform left in them; a thread with its parent's SIMD registers;
//! and the code the host loaded, never an earlier world's at the same addresses. Runs on macOS on
//! Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-start-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn regs(platform: &mut HvfPlatform, arg: Option<&str>) -> String {
    let mut argv = vec![b"regs_at_start".to_vec()];
    argv.extend(arg.map(|a| a.as_bytes().to_vec()));
    let out = platform
        .run(
            &World::new(belljar_testkit::REGS_AT_START.to_vec())
                .image(image())
                .args(argv),
        )
        .expect("the world runs");
    let text = String::from_utf8_lossy(&out.output).into_owned();
    assert_eq!(out.status, 0, "{text}");
    text
}

const CLEAR: &str = "{\"x\":0,\"v\":0,\"tpidr\":0,\"fpcr\":0,\"fpsr\":0";

#[test]
fn a_program_starts_with_every_register_clear() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    assert_eq!(regs(&mut platform, None), format!("{CLEAR}}}\n"));
}

#[test]
fn a_world_after_one_that_filled_its_registers_starts_clear() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    regs(&mut platform, Some("fill"));
    assert_eq!(regs(&mut platform, None), format!("{CLEAR}}}\n"));
    // A thread's kept vCPU, too: the parent's registers are filled before it starts.
    regs(&mut platform, Some("thread"));
    regs(&mut platform, Some("fill"));
    assert!(regs(&mut platform, Some("thread")).starts_with(CLEAR));
}

#[test]
fn a_thread_starts_with_its_parents_simd_registers() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    for _ in 0..3 {
        let text = regs(&mut platform, Some("thread"));
        assert!(text.contains("\"tv\":4294967295"), "{text}");
    }
}

#[test]
fn programs_in_turn_at_the_same_addresses_each_run_their_own_code() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let exiting = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(image());
    let args = World::new(belljar_testkit::ARGS.to_vec())
        .image(image())
        .args(vec![b"args".to_vec(), b"x".to_vec()]);
    for _ in 0..50 {
        let a = platform.run(&exiting).expect("the first program");
        assert_eq!((a.status, a.output.as_slice()), (42, &b"exiting\n"[..]));
        let b = platform.run(&args).expect("the second program");
        assert_eq!(b.status, 0);
        assert!(b.output.ends_with(b"arg: args\narg: x\n"));
    }
}
