//! `execve` on the hypervisor (ADR 0032): a program replaces itself with one from the image, a
//! script runs through its interpreter, a chain of replacements runs, and a refusal is an errno
//! the program sees. Runs on macOS on Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::{ARGS, CAT, EXEC};
use carboy::build::{Source, SourceEntry, SourceError, SourceFile};
use carboy_testkit::{FakeTree, MemSink};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A fake tree whose files named in `exec` have mode 0755: carboy's test tree gives every file
/// 0644, and a program needs an execute bit to run.
struct WithModes {
    tree: FakeTree,
    exec: Vec<Vec<u8>>,
}

impl Source for WithModes {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        let mut entries = self.tree.list(path)?;
        for e in &mut entries {
            let full = if path.is_empty() {
                e.name.clone()
            } else {
                [path, b"/", &e.name].concat()
            };
            if self.exec.contains(&full) {
                e.mode = 0o755;
            }
        }
        Ok(entries)
    }
    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        self.tree.open(path)
    }
    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        self.tree.read_link(path)
    }
}

/// The image of the test programs in `bin`, a script, a program without an execute bit, and a file.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-exec-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("exec.img");
    let mut tree = FakeTree::new();
    tree.file(b"bin/exec", EXEC);
    tree.file(b"bin/args", ARGS);
    tree.file(b"bin/cat", CAT);
    tree.file(b"bin/script", b"#!/bin/args -s\n");
    tree.file(b"bin/noexec", ARGS);
    tree.file(b"hello.txt", b"hello from the image\n");
    let source = WithModes {
        tree,
        exec: ["bin/exec", "bin/args", "bin/cat", "bin/script"]
            .iter()
            .map(|p| p.as_bytes().to_vec())
            .collect(),
    };
    let sink = MemSink::new();
    carboy::build::snapshot_with(&source, &sink, 1).expect("a snapshot");
    std::fs::write(&path, sink.into_bytes()).expect("write image");
    path
}

fn run(platform: &mut HvfPlatform, image: &PathBuf, argv: &[&str]) -> (i32, String) {
    let world = World::new(EXEC.to_vec())
        .image(image)
        .args(argv.iter().map(|a| a.as_bytes().to_vec()).collect());
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

#[test]
fn a_program_replaces_itself_with_one_from_the_image() {
    let _turn = turn();
    let image = image();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (status, text) = run(
        &mut platform,
        &image,
        &["/bin/exec", "/bin/args", "args", "a b", "c"],
    );
    assert_eq!(
        (status, text.as_str()),
        (
            0,
            "registers: clear\narg: args\narg: a b\narg: c\nenv: FROM=exec\n"
        )
    );
    let (status, text) = run(
        &mut platform,
        &image,
        &["/bin/exec", "/bin/cat", "cat", "/hello.txt"],
    );
    assert_eq!((status, text.as_str()), (0, "hello from the image\n"));
}

#[test]
fn a_script_runs_through_its_interpreter() {
    let _turn = turn();
    let image = image();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (status, text) = run(
        &mut platform,
        &image,
        &["/bin/exec", "/bin/script", "script", "x"],
    );
    assert_eq!(status, 0, "{text}");
    assert_eq!(
        text,
        "registers: clear\narg: /bin/args\narg: -s\narg: /bin/script\narg: x\nenv: FROM=exec\n"
    );
}

#[test]
fn a_chain_of_replacements_runs_to_its_end() {
    let _turn = turn();
    let image = image();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (status, text) = run(&mut platform, &image, &["/bin/exec", "chain", "200"]);
    assert_eq!((status, text.as_str()), (0, "chain done\n"));
}

#[test]
fn a_refused_execve_is_an_errno_and_the_program_goes_on() {
    let _turn = turn();
    let image = image();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (status, text) = run(&mut platform, &image, &["/bin/exec", "/bin/noexec", "x"]);
    assert_eq!(
        (status, text.as_str()),
        (4, "execve refused: 13\n"),
        "EACCES"
    );
    let (status, text) = run(&mut platform, &image, &["/bin/exec", "/bin/none", "x"]);
    assert_eq!(
        (status, text.as_str()),
        (4, "execve refused: 2\n"),
        "ENOENT"
    );
    let (status, text) = run(&mut platform, &image, &["/bin/exec", "/hello.txt", "x"]);
    assert_eq!(
        (status, text.as_str()),
        (4, "execve refused: 13\n"),
        "a file of mode 0644"
    );
}
