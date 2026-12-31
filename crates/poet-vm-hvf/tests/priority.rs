//! A world's priority (ADR 77cj), seen from the system: the base priority macOS gives each host
//! thread the world runs on. Runs on macOS on Apple silicon.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::time::{Duration, Instant};

use poet_vm::{Cancel, Error, Platform, Priority, World};
use poet_vm_hvf::HvfPlatform;

/// `struct proc_threadinfo` of `<sys/proc_info.h>`.
#[repr(C)]
struct ThreadInfo {
    user_time: u64,
    system_time: u64,
    cpu_usage: i32,
    policy: i32,
    run_state: i32,
    flags: i32,
    sleep_time: i32,
    curpri: i32,
    priority: i32,
    maxpriority: i32,
    name: [u8; 64],
}

const PROC_PIDTHREADINFO: i32 = 5;
const PROC_PIDLISTTHREADS: i32 = 6;

unsafe extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut u8, size: i32) -> i32;
}

/// The base priority of each thread of this process, by its name.
fn threads() -> Vec<(String, i32)> {
    let pid = std::process::id() as i32;
    let mut ids = [0u64; 256];
    // SAFETY: the buffer is as long as the size given.
    let len = unsafe { proc_pidinfo(pid, PROC_PIDLISTTHREADS, 0, ids.as_mut_ptr().cast(), 2048) };
    let mut out = Vec::new();
    for &id in &ids[..(len.max(0) as usize / 8).min(ids.len())] {
        // SAFETY: zero is a valid value of every field.
        let mut info: ThreadInfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<ThreadInfo>() as i32;
        // SAFETY: the buffer is `info`, `size` bytes long.
        let got =
            unsafe { proc_pidinfo(pid, PROC_PIDTHREADINFO, id, (&raw mut info).cast(), size) };
        if got == size {
            let end = info.name.iter().position(|&b| b == 0).unwrap_or(64);
            let name = String::from_utf8_lossy(&info.name[..end]).into_owned();
            out.push((name, info.priority));
        }
    }
    out
}

fn image() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("poet-vm-priority-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = poet_vm_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, poet_vm_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

/// The base priority of the threads named `name`, once there are `count` of them and all have
/// `want`, or what they had when 20 seconds passed.
fn wait_for(name: &str, count: usize, want: i32) -> Vec<i32> {
    let start = Instant::now();
    loop {
        let seen: Vec<i32> = threads()
            .into_iter()
            .filter(|(n, _)| n == name)
            .map(|(_, p)| p)
            .collect();
        let done = seen.len() >= count && seen.iter().all(|&p| p == want);
        if done || start.elapsed() > Duration::from_secs(20) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_worlds_threads_run_at_its_priority_and_a_kept_thread_takes_the_next_worlds() {
    // The base priorities macOS gives a thread of each class.
    const BACKGROUND: i32 = 4;
    const UTILITY: i32 = 20;
    const DEFAULT: i32 = 31;
    // The answer comes back on a channel: a thread joined while it runs takes the class of the
    // thread that joins it, which would hide the world's.
    type Seen = (Priority, i32, Vec<i32>, Vec<i32>, Vec<i32>);
    let (tx, rx) = std::sync::mpsc::channel::<Vec<Seen>>();
    let caller = std::thread::Builder::new()
        .name("bj-caller".into())
        .spawn(move || {
            let mut platform = HvfPlatform::new().expect("the platform");
            let image = image();
            let mut seen = Vec::new();
            for (priority, want) in [
                (Priority::Background, BACKGROUND),
                (Priority::Utility, UTILITY),
                (Priority::Normal, DEFAULT),
            ] {
                let cancel = Cancel::new();
                // Two threads spin on kept vCPUs while the caller's thread runs the first, asleep.
                let world = World::new(poet_vm_testkit::FOREVER.to_vec())
                    .image(&image)
                    .args(vec![b"forever".to_vec(), b"threads".to_vec()])
                    .priority(priority)
                    .cancelled_by(&cancel);
                let watcher = {
                    let cancel = cancel.clone();
                    std::thread::spawn(move || {
                        let vcpus = wait_for("poet-vm-vcpu", 2, want);
                        let caller = wait_for("bj-caller", 1, want);
                        cancel.cancel();
                        (vcpus, caller)
                    })
                };
                assert_eq!(platform.run(&world), Err(Error::Cancelled));
                let (vcpus, during) = watcher.join().expect("the watcher");
                let after = wait_for("bj-caller", 1, DEFAULT);
                seen.push((priority, want, vcpus, during, after));
            }
            let _ = tx.send(seen);
        })
        .expect("the caller's thread");
    let seen = rx.recv().expect("the caller's answer");
    caller.join().expect("the caller");
    for (priority, want, vcpus, during, after) in seen {
        assert!(
            vcpus.len() >= 2 && vcpus.iter().all(|&p| p == want),
            "{priority:?}: the kept vCPUs' threads run at {want}, saw {vcpus:?}"
        );
        assert_eq!(
            during,
            [want],
            "{priority:?}: the caller's thread runs the world at {want}"
        );
        assert_eq!(
            after,
            [DEFAULT],
            "{priority:?}: the caller's thread has its own class back after the run"
        );
    }
}
