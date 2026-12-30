//! Signals on the hypervisor: a handler's frame and `rt_sigreturn`, a wait that a signal
//! cuts short, the default actions, and a process that never calls the sentry ended by `kill`. Runs
//! on macOS on Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod modes;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::SIGNALS;
use belljar_testkit::image::{FakeTree, MemSink};

static TURN: Mutex<()> = Mutex::new(());

#[test]
#[ignore = "set BELLJAR_TIMER_THREAD to the static glibc fixture"]
fn glibc_timer_runs_its_thread_callback() {
    let _turn = turn();
    let path = std::env::var_os("BELLJAR_TIMER_THREAD").unwrap();
    let world = World::new(std::fs::read(path).unwrap())
        .image(image())
        .args(vec![b"timer-thread".to_vec()]);
    let mut platform = HvfPlatform::new().unwrap();
    let out = platform.run(&world).unwrap();
    assert_eq!(out.status, 0, "{out:?}");
    assert_eq!(out.output, b"callback 42\n");
}

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The image of `bin/signals`, with its execute bit.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-signals-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("signals.img");
    let mut tree = FakeTree::new();
    tree.file(b"bin/signals", SIGNALS);
    let source = modes::WithModes::new(tree, &["bin/signals"]);
    let sink = MemSink::new();
    belljar_image::build::snapshot_with(&source, &sink, 1).expect("a snapshot");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    path
}

fn run(args: &[&str]) -> (i32, String) {
    let mut argv = vec![b"/bin/signals".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(SIGNALS.to_vec()).image(image()).args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_handler_runs_on_a_frame_and_rt_sigreturn_restores_every_register() {
    let _turn = turn();
    assert_eq!(run(&["handler"]), (0, "handler ok\n".to_string()));
}

#[test]
fn a_thread_blocked_in_read_is_cut_short_by_tgkill_as_cargos_jobserver_needs() {
    let _turn = turn();
    assert_eq!(run(&["eintr"]), (0, "eintr ok\n".to_string()));
}

#[test]
fn a_read_cut_short_starts_again_with_sa_restart() {
    let _turn = turn();
    assert_eq!(run(&["restart"]), (0, "restart ok\n".to_string()));
}

#[test]
fn a_sibling_interrupts_computation_without_a_call() {
    let _turn = turn();
    assert_eq!(run(&["spin"]), (0, "spin ok\n".to_string()));
}

#[test]
fn a_sleep_is_cut_short_by_a_signal_from_another_thread() {
    let _turn = turn();
    assert_eq!(run(&["sleep"]), (0, "sleep ok\n".to_string()));
}

#[test]
fn a_blocked_signal_is_pending_until_it_is_unblocked() {
    let _turn = turn();
    assert_eq!(run(&["mask"]), (0, "mask ok\n".to_string()));
}

#[test]
fn kill_ends_a_process_that_never_calls_the_sentry_and_a_signal_to_oneself_ends_a_child() {
    let _turn = turn();
    assert_eq!(run(&["kill"]), (0, "kill ok\n".to_string()));
}

#[test]
fn sigpipe_ends_a_writer_unless_it_is_ignored() {
    let _turn = turn();
    assert_eq!(run(&["pipe"]), (0, "pipe ok\n".to_string()));
}

#[test]
fn a_childs_end_runs_its_parents_sigchld_handler() {
    let _turn = turn();
    assert_eq!(run(&["chld"]), (0, "chld ok\n".to_string()));
}

#[test]
fn a_handler_runs_on_the_alternate_stack_when_it_asks() {
    let _turn = turn();
    assert_eq!(run(&["altstack"]), (0, "altstack ok\n".to_string()));
}

#[test]
fn sigsuspend_waits_with_its_mask_until_a_signal_or_a_childs_end_as_a_shells_wait_does() {
    let _turn = turn();
    assert_eq!(run(&["suspend"]), (0, "suspend ok\n".to_string()));
}

#[test]
fn a_childs_end_cuts_its_parents_sleep_short_and_runs_the_handler() {
    let _turn = turn();
    assert_eq!(run(&["chldsleep"]), (0, "chldsleep ok\n".to_string()));
}

#[test]
fn a_timer_cuts_short_a_read_a_sleep_and_a_futex_wait_and_runs_again_by_its_interval() {
    let _turn = turn();
    assert_eq!(run(&["alarm"]), (0, "alarm ok\n".to_string()));
}

#[test]
fn a_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_sigalrm() {
    let _turn = turn();
    assert_eq!(run(&["alarmkill"]).0, 128 + 14);
}

/// Before POSIX timers were answered, `timer_create` (107) ended the world as an unknown call.
#[test]
fn a_posix_timer_ends_a_sleeping_child_as_coreutils_timeout_does() {
    let _turn = turn();
    assert_eq!(run(&["timeout"]), (0, "timeout ok\n".to_string()));
}

#[test]
fn a_posix_timer_whose_signal_is_not_caught_ends_the_world_with_128_plus_sigalrm() {
    let _turn = turn();
    assert_eq!(run(&["timerkill"]).0, 128 + 14);
}
