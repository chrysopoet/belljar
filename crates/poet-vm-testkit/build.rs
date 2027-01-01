//! Builds the test programs (`programs/*.c`) as static aarch64 Linux executables, for the tests
//! and the measurements. Needs `clang` and `ld.lld`; `POET_VM_TEST_CLANG` and `POET_VM_TEST_LLD`
//! name other ones.
//!
//! Only a build for macOS on Apple silicon builds them: the programs run only on the platform of
//! Hypervisor.framework, so a build for another system needs neither tool, and the crate gives no
//! programs there.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The programs, by name. Each is built to `OUT_DIR/<name>.elf`.
const PROGRAMS: &[&str] = &[
    "read_tree",
    "replay",
    "cat",
    "scoped",
    "link",
    "stdio",
    "tty",
    "exit_status",
    "unknown_call",
    "fault",
    "bench_calls",
    "write_ring",
    "ring_forge",
    "write_tree",
    "fifo",
    "spill_big",
    "map_files",
    "map_shift",
    "copies",
    "residue",
    "simd_kept",
    "heap",
    "heap_release",
    "heap_loop",
    "write_big",
    "write_small",
    "touch_big",
    "threads",
    "exec",
    "args",
    "auxv",
    "pipes",
    "events",
    "inotify",
    "spawn",
    "fork",
    "signals",
    "devices",
    "regs_at_start",
    "forever",
    "locks",
    "pause",
    "determinism",
    "protections",
    "recovery_probe",
];

/// The programs built a second time, linked at 0x10000 (`programs/low.ld`) to `<name>_low.elf`:
/// a program below the sentry's block, in its first 2 MiB, where Go links its programs.
const LOW_PROGRAMS: &[&str] = &[
    "exit_status",
    "heap",
    "threads",
    "fork",
    "exec",
    "args",
    "fault",
];

/// The position-independent programs: an interpreter, and a program that names it by
/// the path [`INTERP_PATH`]. Each is built with its entry and its interpreter, if any.
const PIE_PROGRAMS: &[(&str, &str, Option<&str>)] = &[
    ("pie_interp", "_start_interp", None),
    ("pie_main", "_start", Some(INTERP_PATH)),
];

/// The path `pie_main` names as its interpreter.
const INTERP_PATH: &str = "/lib/ld-poet-vm-test.so";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // A directory's own mtime does not change when a file in it does, so each source is listed.
    for name in PROGRAMS
        .iter()
        .chain(PIE_PROGRAMS.iter().map(|(n, _, _)| n))
    {
        println!("cargo:rerun-if-changed=programs/{name}.c");
    }
    println!("cargo:rerun-if-changed=programs/sys.h");
    println!("cargo:rerun-if-changed=programs/clone.h");
    println!("cargo:rerun-if-changed=programs/program.ld");
    println!("cargo:rerun-if-changed=programs/low.ld");
    println!("cargo:rerun-if-env-changed=POET_VM_TEST_CLANG");
    println!("cargo:rerun-if-env-changed=POET_VM_TEST_LLD");
    if env::var("TARGET").unwrap_or_default() != "aarch64-apple-darwin" {
        return;
    }
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let clang = env::var("POET_VM_TEST_CLANG").unwrap_or_else(|_| "clang".into());
    let lld = env::var("POET_VM_TEST_LLD").unwrap_or_else(|_| "ld.lld".into());
    let programs = Path::new("programs");
    let script = programs.join("program.ld");
    for name in PROGRAMS {
        let source = programs.join(format!("{name}.c"));
        let object = out.join(format!("{name}.o"));
        let elf = out.join(format!("{name}.elf"));
        run(Command::new(&clang)
            .args([
                "--target=aarch64-linux-gnu",
                "-O2",
                "-ffreestanding",
                "-fno-stack-protector",
                "-fno-pic",
                "-mgeneral-regs-only",
                "-fno-builtin",
                "-Wall",
                "-Werror",
                "-c",
            ])
            .arg(&source)
            .arg("-o")
            .arg(&object));
        run(Command::new(&lld)
            .args(["-static", "-T"])
            .arg(&script)
            .arg("-o")
            .arg(&elf)
            .arg(&object));
    }
    let low_script = programs.join("low.ld");
    for name in LOW_PROGRAMS {
        // The object of the first loop is the same code: only the address differs.
        let object = out.join(format!("{name}.o"));
        let elf = out.join(format!("{name}_low.elf"));
        run(Command::new(&lld)
            .args(["-static", "-T"])
            .arg(&low_script)
            .arg("-o")
            .arg(&elf)
            .arg(&object));
    }
    for (name, entry, interp) in PIE_PROGRAMS {
        let source = programs.join(format!("{name}.c"));
        let object = out.join(format!("{name}.o"));
        let elf = out.join(format!("{name}.elf"));
        run(Command::new(&clang)
            .args([
                "--target=aarch64-linux-gnu",
                "-O2",
                "-ffreestanding",
                "-fno-stack-protector",
                "-fPIE",
                "-mgeneral-regs-only",
                "-fno-builtin",
                "-Wall",
                "-Werror",
                "-c",
            ])
            .arg(&source)
            .arg("-o")
            .arg(&object));
        let mut link = Command::new(&lld);
        link.args(["-pie", "-e", entry, "-z", "max-page-size=4096"]);
        match interp {
            Some(path) => link.arg(format!("--dynamic-linker={path}")),
            None => link.arg("--no-dynamic-linker"),
        };
        run(link.arg("-o").arg(&elf).arg(&object));
    }
}

fn run(cmd: &mut Command) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("cannot start {cmd:?}: {e}"));
    assert!(status.success(), "{cmd:?} failed: {status}");
}
