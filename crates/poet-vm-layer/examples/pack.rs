//! Pack a folder into a poet-vm snapshot image.
//!
//! Usage: `cargo run -q -p poet-vm-layer --example pack -- SOURCE_DIR OUTPUT_IMAGE`

use std::env;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [source, output] = args.as_slice() else {
        eprintln!("usage: pack SOURCE_DIR OUTPUT_IMAGE");
        return ExitCode::from(2);
    };
    match poet_vm_layer::snapshot(&poet_vm_layer::DirSource::new(source), Path::new(output)) {
        Ok(made) => {
            println!("entries={} bytes={}", made.entries, made.len);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("pack failed: {error}");
            ExitCode::FAILURE
        }
    }
}
