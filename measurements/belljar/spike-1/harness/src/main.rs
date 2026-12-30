//! The command of belljar spike 1. Prints one run as JSON on standard output, for ledgerbook.

use std::process::ExitCode;

const USAGE: &str = "usage:
  spike-1 run [--quiet]   run the guest program under the sentry on Hypervisor.framework
  spike-1 host            time getpid and getppid on macOS itself

Each prints one JSON object; `run --quiet` prints nothing. The binary must be signed with the
entitlement com.apple.security.hypervisor. Exit codes: 0 done, 1 the hypervisor or the guest
failed, 2 usage.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--help"] | ["-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        ["run"] => run(false),
        ["run", "--quiet"] => run(true),
        ["host"] => host(),
        _ => {
            eprintln!("spike-1: unknown command\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn run(quiet: bool) -> ExitCode {
    use belljar_spike_1::{SIZE, parse_output, vm};
    let result = vm::run().and_then(|r| {
        let text =
            String::from_utf8(r.output.clone()).map_err(|_| belljar_spike_1::Error::BadOutput)?;
        Ok((r, parse_output(&text)?))
    });
    match result {
        Ok((r, m)) => {
            if !quiet {
                println!(
                    "{{\"getpid_ns\": {:.1}, \"getppid_ns\": {:.1}, \"setup_us\": {:.1}, \"run_us\": {:.1}, \
                     \"exits\": {}, \"status\": {}, \"guest_mem_bytes\": {}, \"granule_4k\": {}}}",
                    m.getpid_ns,
                    m.getppid_ns,
                    r.setup_us,
                    r.run_us,
                    r.exits,
                    r.status,
                    SIZE,
                    r.granule_4k
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("spike-1: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn run(_quiet: bool) -> ExitCode {
    eprintln!("spike-1: run needs Hypervisor.framework, on macOS on Apple silicon");
    ExitCode::from(1)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn host() -> ExitCode {
    use std::time::Instant;
    // Darwin system calls made directly, so no library cache answers them.
    fn darwin_call(nr: u64) -> u64 {
        let r: u64;
        // SAFETY: getpid (20) and getppid (39) take no arguments and touch no memory.
        unsafe { std::arch::asm!("svc #0x80", in("x16") nr, lateout("x0") r, options(nostack)) };
        r
    }
    let time = |nr: u64, calls: u32| {
        let t = Instant::now();
        let mut sum = 0u64;
        for _ in 0..calls {
            sum = sum.wrapping_add(darwin_call(nr));
        }
        std::hint::black_box(sum);
        t.elapsed().as_secs_f64() * 1e9 / calls as f64
    };
    let getpid_ns = time(20, 1_000_000);
    let getppid_ns = time(39, 100_000);
    println!("{{\"getpid_ns\": {getpid_ns:.1}, \"getppid_ns\": {getppid_ns:.1}}}");
    ExitCode::SUCCESS
}

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn host() -> ExitCode {
    eprintln!("spike-1: host times Darwin system calls, on macOS on Apple silicon");
    ExitCode::from(1)
}
