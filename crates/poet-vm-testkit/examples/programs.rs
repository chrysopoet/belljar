//! Writes the test programs to a folder, each as `<name>.elf`, so a measurement names a program by
//! a path that does not change between builds: `cargo run -p poet-vm-testkit --example programs
//! -- DIR`. The programs exist only in a build for macOS on Apple silicon.

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let Some(dir) = std::env::args_os().nth(1) else {
        eprintln!("programs: name the folder to write the programs to");
        std::process::exit(2);
    };
    let dir = std::path::PathBuf::from(dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("programs: cannot create {}: {e}", dir.display());
        std::process::exit(1);
    }
    for (name, bytes) in poet_vm_testkit::PROGRAMS {
        let path = dir.join(format!("{name}.elf"));
        if let Err(e) = std::fs::write(&path, bytes) {
            eprintln!("programs: cannot write {}: {e}", path.display());
            std::process::exit(1);
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("programs: the test programs are built only for macOS on Apple silicon");
    std::process::exit(1);
}
