//! Measures what speculative worlds cost the real one (ADR 77cj). Prints one JSON line.
//!
//!     priority gate --priority normal|utility|background [--worlds N] [--work W] [--reps R]
//!     priority child --priority normal|utility|background
//!
//! `gate` starts `N` (8) processes of this program (`child`), each running a world at the given
//! priority whose two threads spin without end, so together they want more processors than the
//! machine has. It then times, `R` (9) times over, a real world at Normal that does `W` (100)
//! million rounds of arithmetic: once with every child stopped (`SIGSTOP`), and once with them
//! running again. Alone and with them alternate, so a change in the machine's other load falls
//! on both. `slowdown` is the median time with them over the median time alone.

#[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
fn main() {
    eprintln!("priority: the measurement needs macOS on Apple silicon");
    std::process::exit(1);
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
    let priority = match flag("--priority").as_deref() {
        Some("normal") => poet_vm::Priority::Normal,
        Some("utility") => poet_vm::Priority::Utility,
        Some("background") => poet_vm::Priority::Background,
        _ => panic!("--priority normal|utility|background"),
    };
    let label = flag("--priority").unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("gate") => mac::gate(
            &label,
            number("--worlds", 8),
            number("--work", 100),
            number("--reps", 9),
        ),
        Some("child") => mac::child(priority),
        _ => panic!("priority gate|child"),
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod mac {
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use poet_vm::{Platform, Priority, World};
    use poet_vm_hvf::HvfPlatform;

    const SIGSTOP: i32 = 17;
    const SIGCONT: i32 = 19;

    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }

    fn signal(children: &[Child], number: i32) {
        for child in children {
            // SAFETY: a signal to a process this program started and has not waited for.
            let sent = unsafe { kill(child.id() as i32, number) };
            assert_eq!(sent, 0, "a signal to a child");
        }
    }

    fn image() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("poet-vm-priority-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch dir");
        let path = dir.join("tree.img");
        let mut tree = poet_vm_testkit::image::FakeTree::new();
        tree.file(b"README.md", b"hello\n");
        std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
        path
    }

    fn load() -> String {
        let out = Command::new("sysctl").args(["-n", "vm.loadavg"]).output();
        out.ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| s.split_whitespace().nth(1).map(str::to_string))
            .unwrap_or_else(|| "0".into())
    }

    fn median(mut v: Vec<f64>) -> f64 {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    }

    /// A world whose two threads spin without end, at `priority`, until the process is killed.
    pub fn child(priority: Priority) {
        let image = image();
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let world = World::new(poet_vm_testkit::FOREVER.to_vec())
            .image(&image)
            .args(vec![b"forever".to_vec(), b"threads".to_vec()])
            .priority(priority);
        let _ = platform.run(&world);
    }

    pub fn gate(label: &str, worlds: u64, work: u64, reps: u64) {
        let image = image();
        let mut platform = HvfPlatform::new().expect("the hypervisor");
        let real = World::new(poet_vm_testkit::FOREVER.to_vec())
            .image(&image)
            .args(vec![
                b"forever".to_vec(),
                b"work".to_vec(),
                work.to_string().into_bytes(),
            ]);
        let mut time = || {
            let start = Instant::now();
            let out = platform.run(&real).expect("the real world runs");
            assert_eq!(out.status, 0, "the real world ends well");
            start.elapsed().as_secs_f64() * 1e3
        };
        // A first run warms the platform, unmeasured.
        time();
        let exe = std::env::current_exe().expect("this program");
        let mut children: Vec<Child> = (0..worlds)
            .map(|_| {
                Command::new(&exe)
                    .args(["child", "--priority", label])
                    .stdout(Stdio::null())
                    .spawn()
                    .expect("a child starts")
            })
            .collect();
        // The children's worlds start and spin.
        std::thread::sleep(Duration::from_millis(500));
        let (mut alone, mut with) = (Vec::new(), Vec::new());
        for _ in 0..reps {
            signal(&children, SIGSTOP);
            std::thread::sleep(Duration::from_millis(20));
            alone.push(time());
            signal(&children, SIGCONT);
            std::thread::sleep(Duration::from_millis(50));
            with.push(time());
        }
        let alive = children
            .iter_mut()
            .all(|c| c.try_wait().is_ok_and(|s| s.is_none()));
        for child in &mut children {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(image.parent().expect("the scratch dir"));
        let (a, w) = (median(alone.clone()), median(with.clone()));
        let max = |v: &[f64]| v.iter().copied().fold(0.0, f64::max);
        println!(
            "{{\"priority\":\"{label}\",\"worlds\":{worlds},\"alone_ms\":{a:.3},\"with_ms\":{w:.3},\"alone_max_ms\":{:.3},\"with_max_ms\":{:.3},\"slowdown\":{:.4},\"load_1m\":{},\"passed\":{alive}}}",
            max(&alone),
            max(&with),
            w / a,
            load()
        );
    }
}
