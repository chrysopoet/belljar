//! Prints what the testkit's `spawn bench M` prints, for the host: M starts of a program, each
//! waited for, with `std::process::Command`, which is `posix_spawn` and `waitpid` on macOS, so
//! the two are compared on the same work (ADR 0034). Ticks of a 24 MHz clock, as the guest's.
//!
//!     host_spawn M [PROGRAM]      (PROGRAM: /usr/bin/true)

use std::process::Command;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let rounds: u64 = args
        .next()
        .and_then(|a| a.parse().ok())
        .expect("usage: host_spawn M [PROGRAM]");
    let program = args.next().unwrap_or_else(|| "/usr/bin/true".to_string());
    let start = Instant::now();
    for _ in 0..rounds {
        let status = Command::new(&program).status().expect("the program starts");
        assert!(status.success(), "{program} failed: {status}");
    }
    let ticks = start.elapsed().as_nanos() * 24 / 1000;
    println!("{{\"spawn_wait\":{ticks},\"rounds\":{rounds},\"frequency\":24000000}}");
}
