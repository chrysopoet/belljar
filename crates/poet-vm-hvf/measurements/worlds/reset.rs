//! Offline compilation and reset control for Ledgerbook.
#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    panic!("requires Apple silicon");
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    use poet_vm::{Platform, World};
    use poet_vm_image::place::{ImageSource, Placed};
    use poet_vm_layer::MappedImage;
    use std::{env, path::PathBuf};
    let path = |key| PathBuf::from(env::var_os(key).expect("a supplied pack or scratch path"));
    let root = path("ROOT_PACK");
    let rust = path("RUST_PACK");
    let dir = path("V");
    let image = dir.join("world.img");
    let program = dir.join("dash");
    let mode = env::args().nth(1).expect("a reset mode");
    if matches!(mode.as_str(), "prepare" | "prepare-build") {
        let r = MappedImage::open(&root).expect("verified userland");
        let p = MappedImage::open(&rust).expect("verified Rust pack");
        let (r, p) = (r.image(), p.image());
        let dash = r
            .find(b"usr/bin/dash")
            .expect("a valid userland path")
            .expect("dash");
        std::fs::write(&program, r.content(&dash).expect("dash file bytes")).expect("write dash");
        let src = ImageSource::new(&r, 0);
        let pack = ImageSource::new(&p, 1);
        let tree = Placed::new(&src)
            .at(b"tools", &pack)
            .expect("free tools path");
        let sink = poet_vm_testkit::image::MemSink::new();
        if mode == "prepare-build" {
            let project = MappedImage::open(&dir.join("host.img")).expect("vendored project");
            let project = project.image();
            let source = ImageSource::new(&project, 2);
            let build = tree.at(b"carboy", &source).expect("free project path");
            poet_vm_image::build::snapshot_shared(&build, &[r, p, project], &sink, 1)
                .expect("shared build image");
        } else {
            poet_vm_image::build::snapshot_shared(&tree, &[r, p], &sink, 1).expect("shared image");
        }
        std::fs::write(&image, sink.into_bytes()).expect("write image");
        return;
    }
    use poet_vm::Cancel;
    use std::sync::Mutex;
    static STOP: Mutex<Option<Cancel>> = Mutex::new(None);
    assert!(matches!(
        mode.as_str(),
        "control" | "stale" | "fresh" | "arena"
    ));
    let mut platform = poet_vm_hvf::HvfPlatform::new()
        .expect("HVF platform")
        .with_ring(false)
        .with_footprint_probe(|point, _| {
            if point == "read"
                && let Some(stop) = STOP.lock().expect("cancel lock").take()
            {
                stop.cancel();
            }
        });
    let base = World::new(std::fs::read(program).expect("prepared dash"))
        .image(image)
        .shared(root)
        .shared(rust)
        .env(vec![b"PATH=/usr/bin:/bin".to_vec(), b"HOME=/root".to_vec()])
        .memory(512 << 20);
    let shell = |script: &str| {
        base.clone().args(vec![
            b"/usr/bin/dash".to_vec(),
            b"-ec".to_vec(),
            script.as_bytes().to_vec(),
        ])
    };
    let compile = "test ! -e /tmp/source.rs; cat >/tmp/source.rs; /tools/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin/rustc --crate-type=lib --emit=metadata -o /tmp/out /tmp/source.rs; test -s /tmp/out; echo built";
    let mut arena = Vec::new();
    let mut allocations = 0;
    let mut reserved = 0;
    let mut grades = 0;
    let run = dir.join(format!("reset-{}", std::process::id()));
    std::fs::create_dir(&run).expect("new run directory");
    let started = std::time::Instant::now();
    for seed in [27u8, 28] {
        let saved = run.join(format!("saved-{seed}"));
        let failed = run.join(format!("failed-{seed}"));
        let cancelled = run.join(format!("cancelled-{seed}"));
        let mut built = None;
        for phase in ["build", "failure", "cancel", "verify"] {
            let mut work = match phase {
                "build" => shell(compile).layer(&saved),
                "failure" => shell(compile).layer(&failed),
                "cancel" => {
                    let stop = Cancel::new();
                    *STOP.lock().expect("cancel lock") = Some(stop.clone());
                    shell("test ! -e /tmp/source.rs; cat >/tmp/source.rs; echo ready; while :; do :; done").layer(&cancelled).cancelled_by(&stop)
                }
                _ => shell("test -s /tmp/out; cmp - /tmp/source.rs; echo verified")
                    .resume_layer(&saved),
            };
            // Only the input expires on every return. Outputs and layers stay independently owned.
            let bytes = if phase == "failure" {
                256
            } else if seed == 27 {
                262144
            } else {
                65536
            };
            arena.clear();
            if arena.capacity() < bytes {
                arena.reserve_exact(bytes);
                allocations += 1;
                reserved += arena.capacity();
            }
            arena.extend_from_slice(if phase == "failure" {
                b"pub fn broken( //"
            } else {
                b"pub fn ok(){} //"
            });
            arena.resize(bytes, b'a' + seed % 26);
            if phase == "verify" && mode == "stale" {
                arena[0] = b'!';
            }
            work.input = std::mem::take(&mut arena);
            let result = platform.run(&work);
            if mode != "fresh" {
                arena = std::mem::take(&mut work.input);
            }
            if phase == "cancel" {
                assert!(matches!(result, Err(poet_vm::Error::Cancelled)));
                assert!(!cancelled.exists());
                assert!(STOP.lock().expect("cancel lock").is_none());
            } else {
                let out = result.expect("guest execution");
                if phase == "failure" {
                    assert_ne!(out.status, 0);
                    assert!(String::from_utf8_lossy(&out.output).contains("unclosed delimiter"));
                } else {
                    assert_eq!(out.status, 0, "{}", String::from_utf8_lossy(&out.output));
                    if phase == "build" {
                        built = Some(out.output);
                    } else {
                        assert_eq!(out.output, b"verified\n");
                        assert_eq!(built.as_deref(), Some(b"built\n".as_slice()));
                    }
                }
            }
            grades += 1;
        }
    }
    drop(arena);
    let elapsed = started.elapsed().as_micros();
    std::fs::remove_dir_all(run).expect("release run directory");
    if mode == "control" {
        return;
    }
    assert_eq!(allocations, if mode == "arena" { 1 } else { 8 });
    let (peak, retained) = rss();
    println!(
        r#"{{"peak":{peak},"retained":{retained},"us":{elapsed},"allocations":{allocations},"reserved":{reserved},"grades":{grades}}}"#
    );
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn rss() -> (u64, u64) {
    unsafe extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
        fn getrusage(who: i32, buffer: *mut u64) -> i32;
    }
    let mut usage = [0u64; 32];
    let mut current = [0u64; 40];
    // SAFETY: On arm64 Darwin these aligned arrays exceed struct rusage and rusage_info_v4.
    // ru_maxrss follows two timeval values. ri_resident_size follows a UUID and six counters.
    unsafe {
        assert_eq!(getrusage(0, usage.as_mut_ptr()), 0);
        assert_eq!(
            proc_pid_rusage(std::process::id() as i32, 4, current.as_mut_ptr()),
            0
        );
    }
    (usage[4], current[8])
}
