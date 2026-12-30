//! Out-of-process helper binary for `belljar-runner`.
//!
//! Confines macOS `com.apple.security.hypervisor` to this dedicated executable so downstream
//! host applications can embed `belljar` via `HelperPlatform` without signing their main binary.

use std::process::ExitCode;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use belljar_runner::entitlement::has_hypervisor_entitlement;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use belljar_runner::protocol::EXIT_ENTITLEMENT;
use belljar_runner::protocol::{
    EXIT_FAILED, EXIT_NO_PLATFORM, EXIT_PROTOCOL, EXIT_USAGE, PROTOCOL,
};

const HELP: &str = "\
belljar-runner serves belljar Platform requests over framed stdio.

Usage:
  belljar-runner --protocol 1
  belljar-runner --help

Exit codes:
  0  clean shutdown on stdin EOF
  1  platform or protocol failure
  2  invalid arguments
  3  protocol mismatch (stderr prints this runner's protocol number)
  4  no belljar platform on this system
  5  binary lacks com.apple.security.hypervisor entitlement on macOS
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match args.as_slice() {
        [flag, version] if flag == "--protocol" => match version.parse::<u32>() {
            Ok(v) if v == PROTOCOL => {}
            Ok(_) => {
                eprintln!("{PROTOCOL}");
                return ExitCode::from(EXIT_PROTOCOL as u8);
            }
            Err(_) => {
                eprintln!("belljar-runner: invalid protocol version '{version}'");
                return ExitCode::from(EXIT_USAGE as u8);
            }
        },
        _ => {
            eprintln!("belljar-runner: expected `--protocol {PROTOCOL}`");
            return ExitCode::from(EXIT_USAGE as u8);
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if !has_hypervisor_entitlement() {
        eprintln!(
            "belljar-runner: sign this binary with com.apple.security.hypervisor before running"
        );
        return ExitCode::from(EXIT_ENTITLEMENT as u8);
    }

    let mut platform = match belljar_hvf::HvfPlatform::new() {
        Ok(platform) => platform,
        Err(belljar::Error::NoPlatform) => {
            eprintln!("belljar-runner: this system has no belljar platform");
            return ExitCode::from(EXIT_NO_PLATFORM as u8);
        }
        Err(error) => {
            eprintln!("belljar-runner: cannot start platform: {error}");
            return ExitCode::from(EXIT_FAILED as u8);
        }
    };

    if let Err(error) = belljar_runner::serve_stdio(&mut platform) {
        eprintln!("belljar-runner: {error}");
        return ExitCode::from(EXIT_FAILED as u8);
    }
    ExitCode::SUCCESS
}
