//! Out-of-process helper binary for `belljar-runner`.
//!
//! Confines macOS `com.apple.security.hypervisor` to this dedicated executable under macOS App
//! Sandbox by default, so downstream host applications can embed `belljar` via `HelperPlatform`
//! without signing their main binary.

use std::process::ExitCode;

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use belljar_runner::entitlement::{has_app_sandbox_entitlement, has_hypervisor_entitlement};
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use belljar_runner::protocol::EXIT_ENTITLEMENT;
use belljar_runner::protocol::{
    EXIT_FAILED, EXIT_NO_PLATFORM, EXIT_PROTOCOL, EXIT_USAGE, PROTOCOL,
};

const HELP: &str = "\
belljar-runner serves belljar Platform requests over framed stdio.

Usage:
  belljar-runner --protocol 1 [--allow-unsandboxed]
  belljar-runner --help

Options:
  --protocol N          Wire protocol version (must match this runner's version)
  --allow-unsandboxed   Allow running without com.apple.security.app-sandbox on macOS

Exit codes:
  0  clean shutdown on stdin EOF
  1  platform or protocol failure
  2  invalid arguments
  3  protocol mismatch (stderr prints this runner's protocol number)
  4  no belljar platform on this system
  5  binary lacks required macOS entitlements (hypervisor and app-sandbox by default)
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.as_slice(), [flag] if flag == "--help" || flag == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }

    let mut protocol: Option<u32> = None;
    let mut allow_unsandboxed = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--protocol" => {
                if protocol.is_some() || i + 1 >= args.len() {
                    eprintln!("belljar-runner: expected `--protocol {PROTOCOL}`");
                    return ExitCode::from(EXIT_USAGE as u8);
                }
                let version = &args[i + 1];
                match version.parse::<u32>() {
                    Ok(v) => protocol = Some(v),
                    Err(_) => {
                        eprintln!("belljar-runner: invalid protocol version '{version}'");
                        return ExitCode::from(EXIT_USAGE as u8);
                    }
                }
                i += 2;
            }
            "--allow-unsandboxed" => {
                if allow_unsandboxed {
                    eprintln!("belljar-runner: duplicate `--allow-unsandboxed`");
                    return ExitCode::from(EXIT_USAGE as u8);
                }
                allow_unsandboxed = true;
                i += 1;
            }
            other => {
                eprintln!("belljar-runner: unexpected argument '{other}'");
                return ExitCode::from(EXIT_USAGE as u8);
            }
        }
    }

    match protocol {
        Some(v) if v == PROTOCOL => {}
        Some(_) => {
            eprintln!("{PROTOCOL}");
            return ExitCode::from(EXIT_PROTOCOL as u8);
        }
        None => {
            eprintln!("belljar-runner: expected `--protocol {PROTOCOL}`");
            return ExitCode::from(EXIT_USAGE as u8);
        }
    }

    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        if !has_hypervisor_entitlement() {
            eprintln!(
                "belljar-runner: sign this binary with com.apple.security.hypervisor before running"
            );
            return ExitCode::from(EXIT_ENTITLEMENT as u8);
        }
        if !allow_unsandboxed && !has_app_sandbox_entitlement() {
            eprintln!(
                "belljar-runner: sign this binary with com.apple.security.app-sandbox (or pass --allow-unsandboxed)"
            );
            return ExitCode::from(EXIT_ENTITLEMENT as u8);
        }
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    let _ = allow_unsandboxed;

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
