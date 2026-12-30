//! Builds the guest program and the sentry of tuning 1 with clang and ld.lld, for `include_bytes!`.
//! `BELLJAR_SPIKE_CLANG` and `BELLJAR_SPIKE_LLD` name the programs; by default `clang` and `ld.lld`.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn run(cmd: &mut Command) {
    let status = cmd
        .status()
        .unwrap_or_else(|e| panic!("cannot start {cmd:?}: {e}"));
    assert!(status.success(), "{cmd:?} failed: {status}");
}

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let clang = env::var("BELLJAR_SPIKE_CLANG").unwrap_or_else(|_| "clang".into());
    let lld = env::var("BELLJAR_SPIKE_LLD").unwrap_or_else(|_| "ld.lld".into());
    for f in [
        "../guest/sentry.S",
        "../guest/sentry.ld",
        "../guest/program.c",
        "../guest/program.ld",
    ] {
        println!("cargo:rerun-if-changed={f}");
    }
    println!("cargo:rerun-if-env-changed=BELLJAR_SPIKE_CLANG");
    println!("cargo:rerun-if-env-changed=BELLJAR_SPIKE_LLD");

    run(Command::new(&clang)
        .args(["--target=aarch64-none-elf", "-c", "../guest/sentry.S", "-o"])
        .arg(out.join("sentry.o")));
    run(Command::new(&lld)
        .args(["-T", "../guest/sentry.ld", "--oformat=binary", "-o"])
        .arg(out.join("sentry.bin"))
        .arg(out.join("sentry.o")));
    run(Command::new(&clang)
        .args([
            "--target=aarch64-linux-gnu",
            "-O2",
            "-ffreestanding",
            "-fno-stack-protector",
            "-fno-pic",
            "-mgeneral-regs-only",
            "-fno-builtin",
            "-c",
            "../guest/program.c",
            "-o",
        ])
        .arg(out.join("program.o")));
    run(Command::new(&lld)
        .args(["-static", "-T", "../guest/program.ld", "-o"])
        .arg(out.join("program.elf"))
        .arg(out.join("program.o")));
}
