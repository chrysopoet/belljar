//! Measures clones of a running world (ADR pn7j). Each mode prints one JSON line.
//!
//!     clone gate  [--image IMAGE] --mib M --write W [--clones N] [--gap MS]
//!     clone swarm [--image IMAGE] --mib M --write W --count N [--fresh | --unchecked]
//!     clone discard [--image IMAGE] --mib M --write W --count N
//!     clone pool [--prepare 0|1|2|3|4|5]
//!     clone seed --image IMAGE --snapshot FILE
//!     clone worker --image IMAGE --snapshot FILE --checked ID [--prepare 1]
//!     clone child --image IMAGE --snapshot FILE [--checked ID] --input TEXT [--fresh M]
//!     clone tool  --image IMAGE --snapshot FILE --input TEXT [--fresh] -- PROGRAM ARGS...
//!
//! `gate` keeps a world of `pause M` (M MiB filled) on one kept platform, then makes `N` clones,
//! each `MS` (20) after the last, and times each clone's whole `run` with no input, so its
//! program ends at once: the median is the time a clone takes to be made, run and end. Then one
//! clone writes `W` MiB and sleeps, and its footprint over the idle platform's is read meanwhile:
//! `charged_mib` against `written_mib`.
//!
//! `swarm` keeps the same world, then starts `N` processes of this program (`child`), each with
//! its own platform, running one clone that writes `W` MiB and sleeps 2 s. While all sleep it sums
//! their footprints. With `--fresh`, each child runs `pause M` from its start instead, the world a
//! clone saves. Each child is given the snapshot's identity (`--checked`, ADR a9w2), so its first
//! clone does not read the file for its digest; with `--unchecked` it is not, and reads it. Each
//! child times its first clone (`first_ms`) and reports its footprint at four points (at its start,
//! with its platform made, after its first clone, and after its measured clone ended), so the cost
//! over the pages a clone wrote is split into the process, the platform, what a first clone
//! leaves, and the world.
//! `discard` keeps one platform and, `N` times, starts a clone that writes `W` MiB and sleeps,
//! cancels it, and times the cancel until `run` returns (`discard_ms`) and until the footprint is
//! back to the idle platform's (`released_ms`). `tool` times a clone of a world of any program kept at its read of standard input,
//! such as an interpreter with its modules loaded (the snapshot is made with `--keep` the first
//! time), or with `--fresh` the same program run whole with the input.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("clone: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(String::as_str).unwrap_or("");
    let flag = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let number = |name: &str, default: u64| {
        flag(name).map_or(default, |v| {
            v.parse()
                .unwrap_or_else(|_| panic!("{name} needs a number"))
        })
    };
    // `gate` and `swarm` run `pause`, which reads no file: without `--image` they make a small
    // image of their own, and remove it at the end.
    let made =
        flag("--image").is_none() && matches!(mode, "gate" | "idle" | "swarm" | "discard" | "pool");
    let image = match flag("--image") {
        Some(path) => std::path::PathBuf::from(path),
        None if made => mac::small_image(),
        None => panic!("--image IMAGE"),
    };
    match mode {
        "seed" => mac::seed(&image, flag("--snapshot").expect("--snapshot")),
        "worker" => mac::worker(
            &image,
            flag("--snapshot").expect("--snapshot"),
            flag("--checked").expect("--checked").parse().expect("id"),
            number("--prepare", 0) == 1,
        ),
        "pool" => mac::pool(&image, number("--prepare", 0)),
        "pool-child" => mac::pool_child(
            &image,
            flag("--snapshot").expect("--snapshot"),
            flag("--checked")
                .expect("--checked")
                .parse()
                .expect("snapshot identity"),
            number("--prepare", 0),
        ),
        "idle" => mac::idle(
            &image,
            number("--gap", 20),
            number("--probe", 0) == 1,
            number("--prepare", 0) == 1,
        ),
        "gate" => mac::gate(
            &image,
            number("--mib", 64),
            number("--write", 8),
            number("--clones", 51),
            number("--gap", 20),
        ),
        "swarm" => mac::swarm(
            &image,
            number("--mib", 64),
            number("--write", 1),
            number("--count", 1),
            args.iter().any(|a| a == "--fresh"),
            args.iter().any(|a| a == "--unchecked"),
        ),
        "discard" => mac::discard(
            &image,
            number("--mib", 64),
            number("--write", 32),
            number("--count", 21),
        ),
        "child" => mac::child(
            &image,
            flag("--snapshot").map(std::path::PathBuf::from),
            flag("--checked").map(|c| c.parse().expect("--checked needs a snapshot's identity")),
            flag("--input").unwrap_or_default(),
            flag("--fresh").map(|m| m.parse().expect("--fresh needs a number")),
        ),
        "tool" => {
            let program: Vec<String> = args
                .iter()
                .skip_while(|a| *a != "--")
                .skip(1)
                .cloned()
                .collect();
            mac::tool(
                &image,
                std::path::Path::new(&flag("--snapshot").expect("--snapshot FILE")),
                flag("--input").unwrap_or_default(),
                args.iter().any(|a| a == "--fresh"),
                &program,
            )
        }
        other => panic!("unknown mode {other:?}: gate, idle, swarm, child or tool"),
    }
    if made {
        let _ = std::fs::remove_file(&image);
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac {
    use std::io::{BufRead, BufReader};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use poet_vm::{Platform, World};
    use poet_vm_hvf::HvfPlatform;
    use poet_vm_hvf::footprint::process_footprint;

    const MIB: f64 = (1u64 << 20) as f64;

    /// A carboy image of one small file, in the temporary directory.
    pub fn small_image() -> PathBuf {
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"a world kept and cloned\n");
        let path = std::env::temp_dir().join(format!("poet-vm-clone-{}.img", std::process::id()));
        std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write the image");
        path
    }

    fn pause(image: &Path, mib: u64) -> World {
        World::new(poet_vm_testkit::PAUSE.to_vec())
            .image(image)
            .args(vec![b"pause".to_vec(), mib.to_string().into_bytes()])
    }

    fn snapshot_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "poet-vm-clone-{}-{tag}.snapshot",
            std::process::id()
        ))
    }

    fn load() -> String {
        let out = Command::new("sysctl").args(["-n", "vm.loadavg"]).output();
        out.ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.split_whitespace().nth(1).map(str::to_string))
            .unwrap_or_else(|| "0".into())
    }

    thread_local! {
        static MARKS: std::cell::RefCell<Vec<(&'static str, Instant)>> = std::cell::RefCell::new(Vec::with_capacity(4));
        static FAULTS: std::cell::Cell<[(i64, i64); 3]> = const { std::cell::Cell::new([(-1, -1); 3]) };
    }

    fn faults() -> (i64, i64) {
        let mut usage = std::mem::MaybeUninit::uninit();
        // SAFETY: the kernel receives space for one rusage. Read only on success.
        let usage = unsafe {
            assert_eq!(libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()), 0);
            usage.assume_init()
        };
        (usage.ru_minflt, usage.ru_majflt)
    }

    fn mark_faults(name: &'static str) {
        let mut samples = FAULTS.get();
        if name == "enter" {
            samples[0] = faults();
        }
        MARKS.with_borrow_mut(|marks| marks.push((name, Instant::now())));
        if name == "exit" {
            samples[1] = faults();
        }
        if name == "output" {
            samples[2] = faults();
        }
        FAULTS.set(samples);
    }

    // Same request length, with a different number of MiB dirtied before output.
    fn request_bytes(mode: u64) -> &'static [u8] {
        match mode {
            0..=2 => b" ",
            3 => b"w00r",
            4 => b"w01r",
            5 => b"w64r",
            _ => panic!("unknown preparation mode"),
        }
    }

    fn checked_reply(mode: u64, output: &[u8]) -> bool {
        if mode <= 2 {
            return output == b"read 1\n";
        }
        let written = [0, 1, 64][(mode - 3) as usize] << 20;
        let sum = (0..(64_u64 << 20)).step_by(4096).fold(0_u64, |sum, i| {
            sum.wrapping_mul(31)
                .wrapping_add(i + 1 + u64::from(i < written))
        });
        output == format!("sum={sum}\nread 4\n").as_bytes()
    }

    #[test]
    fn a_stale_clone_reply_fails_the_other_write_sizes() {
        for (mode, pages) in [(3, 0), (4, 256), (5, 16384)] {
            let mut checksum = 0_u64;
            for page in 0..16384 {
                let word = page * 4096 + if page < pages { 2 } else { 1 };
                checksum = checksum.wrapping_mul(31).wrapping_add(word);
            }
            let reply = format!("sum={checksum}\nread 4\n");
            for candidate in 0..=5 {
                assert_eq!(
                    checked_reply(candidate, reply.as_bytes()),
                    candidate == mode
                );
            }
        }
    }

    pub fn seed(image: &Path, snapshot: String) {
        let made = small_image();
        std::fs::hard_link(&made, image).expect("new image inside scratch");
        std::fs::remove_file(made).expect("remove original image name");
        let snap = HvfPlatform::new()
            .expect("hypervisor")
            .snapshot(&pause(image, 64), Path::new(&snapshot))
            .expect("keep the world");
        println!("{}", snap.checked);
    }

    // Sample the charge before the guest returns and its dirty pages can be cleared.
    pub fn worker(image: &Path, snapshot: String, checked: poet_vm::Checked, prepare: bool) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static LIVE: AtomicU64 = AtomicU64::new(0);
        let mut platform = HvfPlatform::new()
            .expect("hypervisor")
            .with_clone_probe(|name| {
                if name == "output" {
                    LIVE.store(process_footprint(), Ordering::Relaxed);
                }
            });
        if prepare {
            platform = platform.with_prepared_clones();
        }
        let mut world = World::clone_of(snapshot).image(image).checked(checked);
        assert_eq!(platform.run(&world).expect("warm clone").status, 0);
        println!("ready");
        for line in std::io::stdin().lock().lines() {
            let dirty: u64 = line.expect("request").parse().expect("MiB");
            assert!(dirty <= 64);
            let input = format!("w {dirty} r");
            let len = input.len();
            world.input = input.into_bytes();
            LIVE.store(0, Ordering::Relaxed);
            let out = platform.run(&world).expect("wake");
            let live = LIVE.load(Ordering::Relaxed);
            let text = String::from_utf8(out.output).expect("guest output");
            assert_eq!(out.status, 0, "{text}");
            let sum = text
                .strip_prefix("sum=")
                .and_then(|s| s.strip_suffix(&format!("\nread {len}\n")))
                .expect("one reply");
            println!("{sum} {live}");
        }
    }

    /// One waiting process per trial. A pipe carries a request only after
    /// the parent has observed the child's idle footprint.
    pub fn pool(image: &Path, prepare: u64) {
        use std::io::Write;
        let path = snapshot_path("pool");
        let snap = HvfPlatform::new()
            .expect("the hypervisor")
            .snapshot(&pause(image, 64), &path)
            .expect("keep the world");
        let mut child = Command::new(std::env::current_exe().expect("this program"))
            .args(["pool-child", "--image"])
            .arg(image)
            .arg("--snapshot")
            .arg(&path)
            .args([
                "--checked",
                &snap.checked.to_string(),
                "--prepare",
                &prepare.to_string(),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("start the worker");
        let mut lines = BufReader::new(child.stdout.take().expect("piped worker output")).lines();
        assert_eq!(
            lines
                .next()
                .expect("worker ready line")
                .expect("read readiness"),
            "waiting"
        );
        std::thread::sleep(Duration::from_millis(20));
        let idle = footprint_of(child.id()) as f64 / MIB;
        let request = Instant::now();
        child
            .stdin
            .take()
            .expect("piped worker input")
            .write_all(request_bytes(prepare))
            .expect("send one byte");
        let reply = lines.next().expect("worker result").expect("read result");
        let round_trip = request.elapsed().as_secs_f64() * 1e6;
        assert!(child.wait().expect("join worker").success());
        std::fs::remove_file(path).expect("remove snapshot");
        println!(r#"{{"idle":{idle},"round_trip":{round_trip},{reply}}}"#);
    }

    pub fn pool_child(image: &Path, snapshot: String, checked: poet_vm::Checked, mode: u64) {
        let bytes = request_bytes(mode);
        let prepare = mode != 0;
        use std::io::Read;
        let started = Instant::now();
        let probe: fn(&'static str) = if mode >= 3 {
            let _ = faults();
            mark_faults
        } else {
            |name| MARKS.with_borrow_mut(|marks| marks.push((name, Instant::now())))
        };
        let mut platform = HvfPlatform::new()
            .expect("the hypervisor")
            .with_clone_probe(probe);
        let made = Instant::now();
        if mode == 2 {
            let prime = World::new(poet_vm_testkit::EXIT_STATUS.to_vec()).image(image);
            assert_eq!(platform.run(&prime).expect("prime the vCPU").status, 42);
        }
        let primed = Instant::now();
        let world = World::clone_of(snapshot).image(image).checked(checked);
        MARKS.with_borrow_mut(|marks| marks.reserve(8));
        let mut request = None;
        let mut waiting = None;
        let mut receive = || {
            let mut input = vec![0; bytes.len()];
            waiting = Some(Instant::now());
            println!("waiting");
            std::io::stdin()
                .read_exact(&mut input)
                .expect("read request");
            request = Some(Instant::now());
            Some(input)
        };
        let out = if prepare {
            platform.run_waiting_clone(&world, receive)
        } else {
            platform.run(&world.input(receive().expect("one request")))
        }
        .expect("resume clone");
        let returned = Instant::now();
        let request = request.expect("request arrived");
        let mark = |name| {
            MARKS.with_borrow(|marks| {
                marks
                    .iter()
                    .find(|m| m.0 == name)
                    .expect("clone phase recorded")
                    .1
            })
        };
        let us = |a: Instant, b: Instant| b.duration_since(a).as_secs_f64() * 1e6;
        let vm = us(started, made);
        let wait = waiting.expect("worker became ready");
        let prime = us(made, primed);
        let validation = us(if prepare { primed } else { request }, mark("ready"));
        let mapping = us(mark("ready"), mark("mapped"));
        let restore = us(mark("mapped"), mark("restored")) - us(wait, request) * f64::from(prepare);
        let first = us(request, mark("output"));
        let setup = us(mark("restored"), mark("enter"));
        let run = us(mark("enter"), mark("exit"));
        let output = us(mark("exit"), mark("output"));
        let total = us(request, returned);
        if mode >= 3 {
            let [start, exit, reply] = FAULTS.get();
            let (minor, major) = (exit.0 - start.0, exit.1 - start.1);
            let (later_minor, later_major) = (reply.0 - exit.0, reply.1 - exit.1);
            assert!(start.0 >= 0 && start.1 >= 0 && minor >= 0 && major >= 0);
            assert!(later_minor >= 0 && later_major >= 0);
            print!(r#""minor":{minor},"major":{major},"#);
            print!(r#""later_minor":{later_minor},"later_major":{later_major},"#);
        }
        let passed = out.status == 0 && checked_reply(mode, &out.output);
        println!(
            r#""vm":{vm},"prime":{prime},"validation":{validation},"mapping":{mapping},"restore":{restore},"setup":{setup},"run":{run},"output":{output},"first":{first},"total":{total},"passed":{passed}"#
        );
    }

    pub fn idle(image: &Path, gap: u64, probe: bool, prepare: bool) {
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        if prepare {
            platform = platform.with_prepared_clones();
        }
        if probe {
            platform = platform.with_clone_probe(|name| {
                if matches!(name, "ready" | "mapped" | "restored" | "ended") {
                    MARKS.with_borrow_mut(|marks| marks.push((name, Instant::now())));
                }
            });
        }
        let path = snapshot_path("idle");
        platform
            .snapshot(&pause(image, 64), &path)
            .expect("keep the 64 MiB world");
        let clone = || World::clone_of(&path).image(image);
        let first = platform.run(&clone()).expect("prime the clone");
        let mut passed = first.status == 0 && first.output == b"read 0\n";
        let mut samples: [Vec<f64>; 6] = std::array::from_fn(|_| Vec::with_capacity(101));
        for _ in 0..101 {
            MARKS.with_borrow_mut(Vec::clear);
            std::thread::sleep(Duration::from_millis(gap));
            let start = Instant::now();
            let out = platform.run(&clone()).expect("resume the idle clone");
            let end = Instant::now();
            passed &= out.status == 0 && out.output == b"read 0\n";
            samples[0].push((end - start).as_secs_f64() * 1e6);
            if probe {
                MARKS.with_borrow(|marks| {
                    let mut last = start;
                    assert_eq!(marks.len(), 4);
                    for (i, name) in ["ready", "mapped", "restored", "ended"].iter().enumerate() {
                        assert_eq!(marks[i].0, *name);
                        samples[i + 1].push((marks[i].1 - last).as_secs_f64() * 1e6);
                        last = marks[i].1;
                    }
                    samples[5].push((end - last).as_secs_f64() * 1e6);
                });
            }
        }
        let [total, ready, map, restore, run, finish] = samples.map(|mut times| {
            times.sort_by(f64::total_cmp);
            times.get(50).copied().unwrap_or_default()
        });
        println!(
            "{{\"total\":{total},\"ready\":{ready},\"map\":{map},\"restore\":{restore},\"run\":{run},\"finish\":{finish},\"passed\":{passed}}}"
        );
        drop(platform);
        std::fs::remove_file(path).expect("remove the idle snapshot");
    }

    pub fn gate(image: &Path, mib: u64, write: u64, clones: u64, gap: u64) {
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let path = snapshot_path("gate");
        let snap = platform
            .snapshot(&pause(image, mib), &path)
            .expect("the world is kept");
        let clone = |input: &str| {
            World::clone_of(&path)
                .image(image)
                .input(input.as_bytes().to_vec())
        };
        // The first clone checks the snapshot's digest, once for the platform.
        let first = Instant::now();
        let out = platform.run(&clone("")).expect("the first clone");
        let first_us = first.elapsed().as_secs_f64() * 1e6;
        let mut ok = out.status == 0 && out.output == b"read 0\n";
        let mut times = Vec::new();
        for _ in 0..clones {
            std::thread::sleep(Duration::from_millis(gap));
            let t = Instant::now();
            let out = platform.run(&clone("")).expect("a clone");
            times.push(t.elapsed().as_secs_f64() * 1e6);
            ok &= out.status == 0 && out.output == b"read 0\n";
        }
        times.sort_by(f64::total_cmp);
        // The charge: the footprint of a clone that wrote `write` MiB and sleeps, over the idle
        // platform's.
        std::thread::sleep(Duration::from_millis(200));
        let idle = process_footprint();
        let sampler = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            process_footprint()
        });
        let input = format!("w {write} s 800");
        let out = platform.run(&clone(&input)).expect("the writing clone");
        let during = sampler.join().expect("the sampler");
        ok &= out.status == 0;
        let _ = std::fs::remove_file(&path);
        let charged = (during as f64 - idle as f64) / MIB;
        println!(
            "{{\"clone_us\":{:.1},\"clone_min_us\":{:.1},\"clone_max_us\":{:.1},\"first_clone_us\":{:.1},\"snapshot_mib\":{:.2},\"charged_mib\":{:.3},\"written_mib\":{},\"charge_over_written_mib\":{:.3},\"idle_mib\":{:.2},\"load_1m\":{},\"passed\":{}}}",
            times[times.len() / 2],
            times[0],
            times[times.len() - 1],
            first_us,
            snap.memory as f64 / MIB,
            charged,
            write,
            charged - write as f64,
            idle as f64 / MIB,
            load(),
            ok
        );
    }

    pub fn discard(image: &Path, mib: u64, write: u64, count: u64) {
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let path = snapshot_path("discard");
        platform
            .snapshot(&pause(image, mib), &path)
            .expect("the world is kept");
        // The first clone checks the snapshot's digest, once for the platform.
        platform
            .run(&World::clone_of(&path).image(image))
            .expect("the first clone");
        let input = format!("w {write} s 60000");
        let (mut discard, mut released, mut held) = (Vec::new(), Vec::new(), Vec::new());
        let mut ok = true;
        for _ in 0..count {
            std::thread::sleep(Duration::from_millis(100));
            let idle = process_footprint();
            let cancel = poet_vm::Cancel::new();
            let world = World::clone_of(&path)
                .image(image)
                .input(input.clone().into_bytes())
                .cancelled_by(&cancel);
            // The clone writes its MiB in milliseconds, then sleeps: the discard comes meanwhile.
            let canceller = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                let held = process_footprint();
                let at = Instant::now();
                cancel.cancel();
                (held, at)
            });
            let ran = platform.run(&world);
            let returned = Instant::now();
            let (before, at) = canceller.join().expect("the canceller");
            ok &= ran == Err(poet_vm::Error::Cancelled);
            // The world's memory is back once the footprint is within 1 MiB of the idle one.
            let deadline = returned + Duration::from_secs(2);
            while process_footprint() > idle + (1 << 20) && Instant::now() < deadline {
                std::hint::spin_loop();
            }
            let back = Instant::now();
            ok &= back < deadline;
            discard.push(returned.duration_since(at).as_secs_f64() * 1e3);
            released.push(back.duration_since(at).as_secs_f64() * 1e3);
            held.push((before as f64 - idle as f64) / MIB);
        }
        let _ = std::fs::remove_file(&path);
        let median = |v: &mut Vec<f64>| {
            v.sort_by(f64::total_cmp);
            v[v.len() / 2]
        };
        let max = |v: &[f64]| v.iter().copied().fold(f64::MIN, f64::max);
        println!(
            "{{\"discard_ms\":{:.3},\"discard_max_ms\":{:.3},\"released_ms\":{:.3},\"released_max_ms\":{:.3},\"held_mib\":{:.2},\"written_mib\":{write},\"load_1m\":{},\"passed\":{ok}}}",
            median(&mut discard),
            max(&discard),
            median(&mut released),
            max(&released),
            median(&mut held),
            load()
        );
    }

    /// The physical footprint of the process `pid`, as the kernel counts it.
    fn footprint_of(pid: u32) -> u64 {
        #[repr(C)]
        struct RusageInfoV4 {
            uuid: [u8; 16],
            words: [u64; 32],
        }
        unsafe extern "C" {
            fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut RusageInfoV4) -> i32;
        }
        const RUSAGE_INFO_V4: i32 = 4;
        // `ri_phys_footprint` is the 8th word after the UUID in every version of the struct.
        const PHYS_FOOTPRINT: usize = 7;
        let mut info = RusageInfoV4 {
            uuid: [0; 16],
            words: [0; 32],
        };
        // SAFETY: the kernel fills a struct of version 4's size, which this one has room for.
        let code = unsafe { proc_pid_rusage(pid as i32, RUSAGE_INFO_V4, &mut info) };
        assert_eq!(code, 0, "proc_pid_rusage");
        info.words[PHYS_FOOTPRINT]
    }

    pub fn swarm(image: &Path, mib: u64, write: u64, count: u64, fresh: bool, unchecked: bool) {
        let path = snapshot_path("swarm");
        let (memory, checked) = {
            let mut platform = HvfPlatform::new().expect("the hypervisor");
            let snap = platform
                .snapshot(&pause(image, mib), &path)
                .expect("the world is kept");
            (snap.memory, snap.checked)
        };
        let me = std::env::current_exe().expect("this program");
        let input = format!("w {write} s 2000");
        let mut children = Vec::new();
        for _ in 0..count {
            let mut cmd = Command::new(&me);
            cmd.args(["child", "--image"])
                .arg(image)
                .args(["--input", &input]);
            if fresh {
                cmd.args(["--fresh", &mib.to_string()]);
            } else {
                cmd.arg("--snapshot").arg(&path);
                if !unchecked {
                    cmd.args(["--checked", &checked.to_string()]);
                }
            }
            let child = cmd
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("a child");
            children.push(child);
        }
        // Each child says `started` when its clone or world is under way.
        let mut lines = Vec::new();
        for child in &mut children {
            let mut reader = BufReader::new(child.stdout.take().expect("its output"));
            let mut line = String::new();
            reader.read_line(&mut line).expect("a line");
            assert_eq!(line.trim(), "started", "the child started");
            lines.push(reader);
        }
        // The world writes its MiB in milliseconds, then sleeps 2 s: read every footprint meanwhile.
        std::thread::sleep(Duration::from_millis(700));
        let total: u64 = children.iter().map(|c| footprint_of(c.id())).sum();
        let mut ok = true;
        // Each child's footprints: before its platform, after it, after its first clone, and
        // after its measured world's clear; then its first clone's time, in microseconds.
        let mut steps: Vec<[f64; 5]> = Vec::new();
        for (mut child, mut reader) in children.into_iter().zip(lines) {
            let mut line = String::new();
            reader.read_line(&mut line).expect("its result");
            let mut words = line.split_whitespace();
            ok &= words.next() == Some("ok");
            let numbers: Vec<f64> = words.filter_map(|w| w.parse().ok()).collect();
            if let [a, b, c, d, e] = numbers[..] {
                steps.push([a, b, c, d, e]);
            } else {
                ok = false;
            }
            ok &= child.wait().map(|s| s.success()).unwrap_or(false);
        }
        let _ = std::fs::remove_file(&path);
        let sorted = |f: &dyn Fn(&[f64; 5]) -> f64| {
            let mut v: Vec<f64> = steps.iter().map(f).collect();
            v.sort_by(f64::total_cmp);
            v
        };
        let median = |f: &dyn Fn(&[f64; 5]) -> f64| {
            let v = sorted(f);
            v.get(v.len() / 2).copied().unwrap_or(0.0)
        };
        let first = sorted(&|s| s[4] / 1000.0);
        let per_clone = total as f64 / MIB / count as f64;
        println!(
            "{{\"clones\":{count},\"fresh\":{fresh},\"checked\":{},\"total_mib\":{:.2},\"per_clone_mib\":{per_clone:.2},\"over_written_mib\":{:.2},\"process_mib\":{:.2},\"platform_mib\":{:.2},\"first_clone_mib\":{:.2},\"after_mib\":{:.2},\"first_ms\":{:.3},\"first_max_ms\":{:.3},\"snapshot_mib\":{:.2},\"written_mib\":{write},\"load_1m\":{},\"passed\":{ok}}}",
            !fresh && !unchecked,
            total as f64 / MIB,
            per_clone - write as f64,
            median(&|s| s[0] / MIB),
            median(&|s| (s[1] - s[0]) / MIB),
            median(&|s| (s[2] - s[1]) / MIB),
            median(&|s| s[3] / MIB),
            first.get(first.len() / 2).copied().unwrap_or(0.0),
            first.last().copied().unwrap_or(0.0),
            memory as f64 / MIB,
            load()
        );
    }

    pub fn child(
        image: &Path,
        snapshot: Option<PathBuf>,
        checked: Option<poet_vm::Checked>,
        input: String,
        fresh: Option<u64>,
    ) {
        let before = process_footprint();
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let made = process_footprint();
        let mut first = Duration::ZERO;
        let world = match (&snapshot, fresh) {
            (Some(path), None) => {
                // A first clone with no input: it reads the snapshot whole for its digest unless
                // it is told the file was checked; the measured clone never does.
                let mut warm = World::clone_of(path).image(image);
                if let Some(c) = checked {
                    warm = warm.checked(c);
                }
                let started = Instant::now();
                platform.run(&warm).expect("the first clone");
                first = started.elapsed();
                std::thread::sleep(Duration::from_millis(100));
                World::clone_of(path).image(image)
            }
            (None, Some(mib)) => pause(image, mib),
            _ => panic!("--snapshot FILE or --fresh MIB"),
        };
        let warm = process_footprint();
        println!("started");
        let out = platform
            .run(&world.input(input.into_bytes()))
            .expect("the world runs");
        // The clear of the world's memory runs after the run returns: give it time to end.
        std::thread::sleep(Duration::from_millis(100));
        let after = process_footprint();
        // The footprints at each step, for the parent's split of a clone's footprint.
        println!(
            "{} {before} {made} {warm} {after} {}",
            if out.status == 0 { "ok" } else { "failed" },
            first.as_micros()
        );
    }

    pub fn tool(image: &Path, snapshot: &Path, input: String, fresh: bool, program: &[String]) {
        let (exe, args) = program.split_first().expect("-- PROGRAM ARGS...");
        let bytes = std::fs::read(exe).expect("the program");
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let whole = World::new(bytes)
            .image(image)
            .args(program.iter().map(|a| a.as_bytes().to_vec()).collect());
        let _ = args;
        if !snapshot.exists() {
            platform
                .snapshot(&whole, snapshot)
                .expect("the world is kept");
        }
        let world = if fresh {
            whole.input(input.clone().into_bytes())
        } else {
            World::clone_of(snapshot)
                .image(image)
                .input(input.clone().into_bytes())
        };
        // A first run warms the platform, the image's check and the snapshot's digest.
        let first = platform.run(&world).expect("the first run");
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        let out = platform.run(&world).expect("the run");
        let run_ms = t.elapsed().as_secs_f64() * 1e3;
        let memory = std::fs::metadata(snapshot).map(|m| m.len()).unwrap_or(0);
        println!(
            "{{\"run_ms\":{run_ms:.3},\"fresh\":{fresh},\"status\":{},\"output\":{:?},\"snapshot_file_mib\":{:.2},\"load_1m\":{},\"passed\":{}}}",
            out.status,
            String::from_utf8_lossy(&out.output),
            memory as f64 / MIB,
            load(),
            out.status == 0 && out.output == first.output
        );
    }
}
