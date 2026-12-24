//! Measures a program's memory in a world: the process's footprint sampled while the
//! world runs, and the time a program's loop takes. Prints one JSON line.
//!
//!     memory --image IMAGE --reserve BYTES -- PROGRAM [ARGS...]
//!
//! The footprint is the whole process's, so run one measurement at a time. Sampled every 5 ms in a
//! thread of its own; the first sample is taken before the world starts.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("memory: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod measure {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use belljar::{Platform, World};
    use belljar_hvf::{HvfPlatform, WARM_RESERVE, footprint::process_footprint};

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut image = None;
        let mut reserve = WARM_RESERVE;
        let mut rest = Vec::new();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--image" => image = it.next(),
                "--reserve" => {
                    reserve = it
                        .next()
                        .and_then(|v| v.parse().ok())
                        .expect("--reserve BYTES")
                }
                "--" => {
                    rest.extend(it.by_ref());
                    break;
                }
                other => panic!("unknown argument {other}"),
            }
        }
        let image = image.expect("--image IMAGE");
        let program = std::fs::read(&rest[0]).expect("the program");
        let before = process_footprint();

        let samples = Arc::new(Mutex::new(Vec::<u64>::new()));
        let done = Arc::new(AtomicBool::new(false));
        let sampler = {
            let (samples, done) = (samples.clone(), done.clone());
            std::thread::spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    samples
                        .lock()
                        .expect("world measurement requires a complete sample")
                        .push(process_footprint());
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };

        let mut platform = HvfPlatform::new()
            .expect("the platform")
            .with_warm_reserve(reserve);
        let world = World::new(program)
            .image(&image)
            .args(rest.iter().map(|a| a.as_bytes().to_vec()).collect());
        let outcome = platform.run(&world).expect("the world runs");
        done.store(true, Ordering::Relaxed);
        sampler
            .join()
            .expect("world measurement requires a complete sample");
        let samples = samples
            .lock()
            .expect("world measurement requires a complete sample")
            .clone();
        let peak = samples.iter().copied().max().unwrap_or(0);
        // The last samples are the program's spin after its hold: what the world still holds then.
        let tail = samples[samples.len().saturating_sub(10)..]
            .iter()
            .copied()
            .min()
            .unwrap_or(0);
        println!(
            "{{\"status\":{},\"before\":{},\"peak\":{},\"tail\":{},\"added_peak\":{},\"added_tail\":{},\"elapsed_ticks\":{},\"frequency_hz\":{},\"output\":{:?}}}",
            outcome.status,
            before,
            peak,
            tail,
            peak.saturating_sub(before),
            tail.saturating_sub(before),
            outcome.elapsed_ticks,
            outcome.frequency_hz,
            String::from_utf8_lossy(&outcome.output)
        );
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    measure::main();
}
