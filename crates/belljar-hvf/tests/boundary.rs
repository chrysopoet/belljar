//! The boundary port on the hypervisor (ADR nz4h): a socket outside the world's own pairs is
//! decided by the world's port, and the program gets the port's answer. Runs on macOS on Apple
//! silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use belljar::boundary::{Boundary, Crossing, Decision};
use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

/// A sealed image of one file, which every world here reads as its root.
fn image() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("belljar-boundary-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = carboy_testkit::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, carboy_testkit::image_of(&tree, 1)).expect("write image");
    path
}

/// A port that records each crossing it is asked about, and answers every one with `answer`.
#[derive(Clone)]
struct Recorder {
    seen: Arc<Mutex<Vec<Crossing>>>,
    answer: Decision,
}

impl Boundary for Recorder {
    fn decide(&self, crossing: &Crossing) -> Decision {
        self.seen.lock().unwrap().push(crossing.clone());
        self.answer
    }
}

fn recorder(answer: Decision) -> Recorder {
    Recorder {
        seen: Arc::default(),
        answer,
    }
}

/// Runs the socket program with `domain`, in a world with `port`, and returns the program's
/// output and status.
fn run_socket(domain: &str, port: Recorder) -> (String, i32) {
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::SOCKET.to_vec())
        .image(image())
        .args(vec![b"socket".to_vec(), domain.as_bytes().to_vec()])
        .boundary(port);
    let out = platform.run(&world).expect("the world runs");
    (
        String::from_utf8_lossy(&out.output).into_owned(),
        out.status,
    )
}

#[test]
fn a_network_socket_is_refused_with_eacces_when_the_world_has_no_port() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let world = World::new(belljar_testkit::SOCKET.to_vec())
        .image(image())
        .args(vec![b"socket".to_vec(), b"2".to_vec()]);
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output);
    assert_eq!(out.status, 0, "{text}");
    assert_eq!(text.trim(), r#"{"result":-13}"#);
}

#[test]
fn the_port_sees_the_socket_and_its_refusal_reaches_the_program() {
    let _turn = turn();
    let port = recorder(Decision::Refuse { errno: 111 });
    let (text, status) = run_socket("2", port.clone());
    assert_eq!(status, 0, "{text}");
    assert_eq!(text.trim(), r#"{"result":-111}"#);
    assert_eq!(
        *port.seen.lock().unwrap(),
        vec![Crossing::Socket {
            domain: 2,
            kind: 1,
            protocol: 0
        }]
    );
}

#[test]
fn an_allowed_socket_fails_with_enosys_until_the_connection_is_carried() {
    let _turn = turn();
    let (text, status) = run_socket("10", recorder(Decision::Allow));
    assert_eq!(status, 0, "{text}");
    assert_eq!(text.trim(), r#"{"result":-38}"#);
}

#[test]
fn a_unix_socket_is_the_sentry_s_and_never_reaches_the_port() {
    let _turn = turn();
    let port = recorder(Decision::Allow);
    let (text, status) = run_socket("1", port.clone());
    assert_eq!(status, 0, "{text}");
    assert_eq!(text.trim(), r#"{"result":-13}"#);
    assert!(port.seen.lock().unwrap().is_empty());
}
