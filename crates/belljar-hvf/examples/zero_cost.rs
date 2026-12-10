//! Times the cheapest exact reset of guest memory (ADR 0015): zeroing ranges of warm, already
//! mapped memory on the host. Prints one JSON line with the median nanoseconds of each size.
//!
//!     zero_cost --runs N
//!
//! Every size is zeroed in a 64 MiB anonymous mapping that is touched first, so no page faults.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("zero_cost: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use std::time::Instant;

    let mut runs = 1000usize;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--runs" {
            runs = args.next().and_then(|v| v.parse().ok()).expect("--runs N");
        }
    }
    const LEN: usize = 64 << 20;
    let mut region = vec![0u8; LEN];
    for b in region.iter_mut().step_by(16 << 10) {
        *b = 1;
    }
    let sizes: [(&str, usize); 5] = [
        ("4k", 4 << 10),
        ("16k", 16 << 10),
        ("256k", 256 << 10),
        ("1m", 1 << 20),
        ("2m", 2 << 20),
    ];
    let mut out = String::from("{");
    for (i, (name, size)) in sizes.iter().enumerate() {
        let mut times = Vec::with_capacity(runs);
        for r in 0..runs {
            let at = (r * 16_384) % (LEN - size);
            let t = Instant::now();
            region[at..at + size].fill(0);
            std::hint::black_box(&region);
            times.push(t.elapsed().as_nanos() as u64);
        }
        times.sort_unstable();
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("\"zero_{name}_ns\":{}", times[times.len() / 2]));
    }
    out.push('}');
    println!("{out}");
}
