//! Runs a program in a world with the sampler on, and writes the profile and the
//! sentry's link map into a folder, for the organisation's `pcprofile` tool to name each function.
//!
//!     profile --out DIR --image IMAGE [--shared PATH]... [--layer PATH] [--lock-callers yes] [--every-us N] -- PROGRAM [ARGS...]
//!
//! `DIR/samples.json` holds `every_ns`, `rounds`, the program's `status`, and `samples`: each
//! program counter (`pc`, a number), its exception level (`el`: 0 the program, 1 the sentry) and
//! how often it was seen (`count`). `DIR/sentry.map` is the map of the sentry this example runs.
//! Standard output is one JSON line for ledgerbook: `status`, `rounds`, `program_samples` and
//! `sentry_samples`. The interval is 100 µs by default. With `--layer`, the program's writes go to a
//! new carboy layer file at PATH, as `belljar run --layer` does.

/// The platform runs only on macOS on Apple silicon; elsewhere there is nothing to profile.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("profile: a profile needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use belljar::{Platform, World};
    use std::fmt::Write as _;

    const USAGE: &str = "usage: profile --out DIR --image IMAGE [--shared PATH]... [--layer PATH] [--lock-callers yes] [--every-us N] -- PROGRAM [ARGS...]";
    let fail = |message: &str| -> ! {
        eprintln!("profile: {message}");
        std::process::exit(2);
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut shared = Vec::new();
    let mut callers = false;
    let (mut out, mut image, mut layer, mut every_us) = (None, None, None, 100u64);
    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        let value = args.get(i + 1).cloned().unwrap_or_else(|| fail(USAGE));
        match args[i].as_str() {
            "--out" => out = Some(std::path::PathBuf::from(value)),
            "--image" => image = Some(value),
            "--shared" => shared.push(value),
            "--lock-callers" if value == "yes" => callers = true,
            "--layer" => layer = Some(value),
            "--every-us" => {
                every_us = value
                    .parse()
                    .unwrap_or_else(|_| fail("--every-us takes a number"))
            }
            other => fail(&format!("unknown argument {other}\n{USAGE}")),
        }
        i += 2;
    }
    let (Some(out), Some(image)) = (out, image) else {
        fail(USAGE)
    };
    let argv: Vec<Vec<u8>> = args
        .into_iter()
        .skip(i + 1)
        .map(String::into_bytes)
        .collect();
    let Some(path) = argv.first() else {
        fail(USAGE)
    };
    let program = std::fs::read(String::from_utf8_lossy(path).as_ref())
        .unwrap_or_else(|e| fail(&format!("cannot read the program: {e}")));
    let every = std::time::Duration::from_micros(every_us.max(1));
    let mut platform = belljar_hvf::HvfPlatform::new()
        .unwrap_or_else(|e| fail(&e.to_string()))
        .with_samples(every);
    if callers {
        let leaf = belljar_hvf::SENTRY_MAP
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                let start = u64::from_str_radix(fields.next()?, 16).ok()?;
                let size = u64::from_str_radix(fields.nth(1)?, 16).ok()?;
                (fields.last()? == "belljar_sentry::acquire" && size > 0)
                    .then_some(start..start.checked_add(size)?)
            })
            .unwrap_or_else(|| fail("the lock leaf requires a counts build"));
        platform = platform.with_sample_callers(leaf);
    }
    let mut world = World::new(program).image(image).args(argv);
    for path in shared {
        world = world.shared(path);
    }
    if let Some(layer) = layer {
        world = world.layer(layer);
    }
    let outcome = platform.run(&world).unwrap_or_else(|e| {
        eprintln!("profile: {e}");
        std::process::exit(1)
    });
    let profile = platform.last_profile().expect("the sampler was on");
    let mut json = format!(
        "{{\"every_ns\":{},\"rounds\":{},\"status\":{},\"samples\":[",
        profile.every_ns, profile.rounds, outcome.status
    );
    for (i, s) in profile.samples.iter().enumerate() {
        let sep = if i == 0 { "" } else { "," };
        let _ = write!(
            json,
            "{sep}{{\"pc\":{},\"el\":{},\"count\":{}}}",
            s.pc, s.el, s.count
        );
    }
    json.push_str("]}\n");
    std::fs::create_dir_all(&out)
        .unwrap_or_else(|e| fail(&format!("cannot make {}: {e}", out.display())));
    for (name, bytes) in [
        ("samples.json", json.as_bytes()),
        ("sentry.map", belljar_hvf::SENTRY_MAP.as_bytes()),
    ] {
        std::fs::write(out.join(name), bytes).unwrap_or_else(|e| {
            eprintln!("profile: cannot write {name}: {e}");
            std::process::exit(1)
        });
    }
    let at = |el: u8| -> u64 {
        profile
            .samples
            .iter()
            .filter(|s| s.el == el)
            .map(|s| s.count)
            .sum()
    };
    println!(
        "{{\"status\":{},\"rounds\":{},\"program_samples\":{},\"sentry_samples\":{}}}",
        outcome.status,
        profile.rounds,
        at(0),
        at(1)
    );
}
