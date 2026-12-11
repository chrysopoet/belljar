//! `fork` on the hypervisor (ADR 0038): a child in a copy of its parent's memory, shared until
//! either writes a block. Runs on macOS on Apple silicon. One VM per process, so the tests take
//! turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

mod modes;

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::FORK;
use carboy_testkit::{FakeTree, MemSink};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The image of `bin/fork`, with its execute bit.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-fork-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("fork.img");
    let mut tree = FakeTree::new();
    tree.file(b"bin/fork", FORK);
    let source = modes::WithModes::new(tree, &["bin/fork"]);
    let sink = MemSink::new();
    carboy::build::snapshot_with(&source, &sink, 1).expect("a snapshot");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    path
}

fn run(args: &[&str]) -> (i32, String) {
    let mut argv = vec![b"/bin/fork".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let world = World::new(FORK.to_vec()).image(image()).args(argv);
    let mut platform = HvfPlatform::new().expect("the platform");
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_child_and_its_parent_each_see_only_their_own_writes() {
    let _turn = turn();
    assert_eq!(run(&["private"]), (0, "private ok\n".to_string()));
}

#[test]
fn many_children_write_the_same_blocks_and_none_sees_another() {
    let _turn = turn();
    assert_eq!(run(&["many", "8"]), (0, "many ok 8\n".to_string()));
}

#[test]
fn a_grandchild_sees_its_parents_writes_and_not_its_grandparents_later_ones() {
    let _turn = turn();
    assert_eq!(run(&["chain"]), (0, "chain ok\n".to_string()));
}

#[test]
fn the_sentrys_own_writes_into_shared_memory_leave_the_other_space_alone() {
    let _turn = turn();
    assert_eq!(run(&["calls"]), (0, "calls ok\n".to_string()));
}

#[test]
fn the_child_has_its_own_id_and_its_id_word_is_written_in_its_memory_alone() {
    let _turn = turn();
    assert_eq!(run(&["ids"]), (0, "ids ok\n".to_string()));
}

#[test]
fn a_program_run_by_execve_reads_its_own_path_and_getrusage_is_zero() {
    let _turn = turn();
    assert_eq!(run(&["self"]), (0, "self ok\n".to_string()));
}

#[test]
fn a_child_calls_execve_and_is_reaped() {
    let _turn = turn();
    assert_eq!(run(&["exec"]), (0, "exec ok\n".to_string()));
}

#[test]
fn a_fork_costs_no_block_and_a_write_costs_one() {
    let _turn = turn();
    assert_eq!(run(&["memory"]), (0, "memory ok\n".to_string()));
}

#[test]
fn a_fork_that_runs_out_of_tables_leaves_the_parent_as_it_was() {
    let _turn = turn();
    assert_eq!(run(&["tables"]), (0, "tables ok\n".to_string()));
}

#[test]
fn a_child_does_not_see_the_writes_of_a_thread_its_parent_runs() {
    let _turn = turn();
    assert_eq!(run(&["threads"]), (0, "threads ok\n".to_string()));
}

#[test]
fn a_socket_pair_ends_when_the_child_execs_and_carries_what_it_sent() {
    let _turn = turn();
    // The channel `cargo` opens to each process it starts (ADR 0041): the parent waits in
    // `recvfrom`, and reads 0 when the child's `execve` closes its ends.
    assert_eq!(run(&["socket"]), (0, "socket ok\n".to_string()));
}

#[test]
fn a_working_folder_is_inherited_changed_by_a_child_alone_and_used_by_a_relative_execve() {
    let _turn = turn();
    // `chdir` and `getcwd`, a relative `open`, and a child that has its parent's folder and mask
    // (ADR 0042).
    assert_eq!(run(&["cwd"]), (0, "cwd ok\n".to_string()));
}

#[test]
fn a_process_that_ends_with_a_thread_running_ends_in_its_own_space_while_others_make_calls() {
    let _turn = turn();
    // The end of the process runs after the host has stopped its threads, when other processes
    // have made calls meanwhile (ADR 0047): a process that checks its memory all the time must
    // find it as it was.
    assert_eq!(run(&["witness"]), (0, "witness ok\n".to_string()));
}

#[test]
fn threads_fork_and_exec_at_once_and_each_child_gets_its_own_arguments() {
    let _turn = turn();
    // The pattern of a build tool: many threads of one process start programs at the same time.
    assert_eq!(
        run(&["stress", "8", "40"]),
        (0, "stress ok 8 40\n".to_string())
    );
}

#[test]
fn a_process_that_ends_with_a_thread_running_leaves_no_trace_in_the_memory_others_get() {
    let _turn = turn();
    assert_eq!(
        run(&["stress", "8", "200", "spin"]),
        (0, "stress ok 8 200\n".to_string())
    );
}
