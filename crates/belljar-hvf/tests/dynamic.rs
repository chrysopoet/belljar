//! A program with an interpreter on the hypervisor (ADR 0027): the interpreter is read from the
//! image through its links, is placed after the program and given the auxiliary vector, and runs
//! the program. Runs on macOS on Apple silicon. One VM per process, so the tests take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use belljar::{Error, Platform, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::{INTERP_PATH, PIE_INTERP, PIE_MAIN};

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// An image whose interpreter is reached as a merged `/usr` system reaches it: `/lib` is a link to
/// `usr/lib`, and the name in it a link to the file. `with_interp` false leaves the file out.
fn image(name: &str, with_interp: bool) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-dynamic-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join(format!("{name}.img"));
    let mut tree = carboy_testkit::FakeTree::new();
    tree.symlink(b"lib", b"usr/lib");
    let file = INTERP_PATH.rsplit('/').next().expect("a name");
    tree.symlink(format!("usr/lib/{file}").as_bytes(), b"real/ld.so");
    if with_interp {
        tree.file(b"usr/lib/real/ld.so", PIE_INTERP);
    }
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

#[test]
fn a_program_with_an_interpreter_runs_through_it() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(PIE_MAIN.to_vec())
        .image(image("with", true))
        .args(vec![b"pie_main".to_vec()]);
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert!(!text.contains("FAILED"), "{text}");
    assert_eq!(
        text.matches(": ok").count(),
        8,
        "seven checks and the program's line:\n{text}"
    );
    assert!(
        text.ends_with("main: ok\n"),
        "the program ran after its interpreter:\n{text}"
    );
}

#[test]
fn an_interpreter_the_image_lacks_is_refused_by_name() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(PIE_MAIN.to_vec()).image(image("without", false));
    assert_eq!(
        platform.run(&world).err(),
        Some(Error::InterpreterNotFound {
            path: INTERP_PATH.to_string()
        })
    );
}

#[test]
fn a_position_independent_program_without_an_interpreter_runs_where_it_is_placed() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    // The interpreter alone: a program with no interpreter, which finds no AT_BASE and says so.
    let world = World::new(PIE_INTERP.to_vec()).image(image("alone", true));
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert!(
        text.starts_with("the interpreter is told where it is: FAILED"),
        "a static program has AT_BASE 0:\n{text}"
    );
    assert!(out.status > 10, "it stops on its failed checks");
}

/// The Debian 13 arm64 root that `measurements/belljar/step-5b/make-root.sh` of the organisation
/// repository builds, pinned by its carboy digest: dynamically linked programs of glibc 2.41.
const DEBIAN_ROOT: &str = "/tmp/belljar-5b/root.img";
const DEBIAN_ROOT_DIGEST: &str = "c94fa645bc910636a060c64407c6f382709d2d9ac39fb31cdc51ef03befc815b";

fn run_in_debian(
    platform: &mut HvfPlatform,
    image: &std::path::Path,
    argv: &[&str],
) -> (i32, String) {
    let program = std::fs::read(format!("/tmp/belljar-5b/root{}", argv[0])).expect("the program");
    let world = World::new(program)
        .image(image)
        .args(argv.iter().map(|a| a.as_bytes().to_vec()).collect());
    let out = platform.run(&world).expect("the world runs");
    (
        out.status,
        String::from_utf8_lossy(&out.output).into_owned(),
    )
}

/// Real glibc programs run through the real dynamic loader. Opt-in: needs the pinned root image.
#[test]
#[ignore]
fn real_dynamically_linked_programs_run() {
    let _turn = turn();
    let image = PathBuf::from(DEBIAN_ROOT);
    let Ok(bytes) = std::fs::read(&image) else {
        panic!("no {DEBIAN_ROOT}: run make-root.sh first");
    };
    let digest: String = carboy::Image::open(&bytes)
        .expect("the image opens")
        .digest()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(digest, DEBIAN_ROOT_DIGEST, "the pinned root");
    let mut platform = HvfPlatform::new().expect("the platform");

    assert_eq!(
        run_in_debian(&mut platform, &image, &["/usr/bin/true"]),
        (0, String::new())
    );
    let (status, text) = run_in_debian(&mut platform, &image, &["/usr/bin/cat", "/work/README.md"]);
    assert_eq!((status, text.as_str()), (0, "hello\n"));
    let (status, text) = run_in_debian(&mut platform, &image, &["/usr/bin/ls", "/work"]);
    assert_eq!((status, text.as_str()), (0, "README.md\n"));
    let (status, text) = run_in_debian(
        &mut platform,
        &image,
        &["/usr/bin/dash", "-c", "echo $((6 * 7))"],
    );
    assert_eq!((status, text.as_str()), (0, "42\n"));
    let (status, text) = run_in_debian(&mut platform, &image, &["/usr/bin/git", "--version"]);
    assert_eq!(status, 0);
    assert!(text.starts_with("git version "), "{text}");
}
