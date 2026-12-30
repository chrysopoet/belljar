//! The boundary port on the hypervisor (ADR nz4h): a world's sockets connect through its port,
//! which carries each connection over a host stream, and a world with no port makes none. Runs
//! on macOS on Apple silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use belljar::boundary::{Address, Boundary, Crossing, Decision, Link};
use belljar::{Platform, World};
use belljar_hvf::HvfPlatform;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn scratch() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bj-link-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// A sealed image of one file, which every world here reads as its root.
fn image() -> PathBuf {
    let path = scratch().join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

/// An echo server on a host Unix socket: each connection's first line comes back as "pong:" and
/// the line, then the connection closes.
fn echo_server(name: &str) -> PathBuf {
    let path = scratch().join(name);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind the echo socket");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut line = String::new();
                let mut reader = BufReader::new(&stream);
                if reader.read_line(&mut line).is_ok() {
                    let _ = (&stream).write_all(format!("pong:{line}").as_bytes());
                }
            });
        }
    });
    path
}

/// A server that answers each of the first `answers` lines of a connection, at a Unix socket in
/// the scratch folder; with `after_go`, a line is answered only once the next line, `go`, came.
fn answer_server(name: &str, answers: usize, after_go: bool) -> PathBuf {
    let path = scratch().join(name);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind the socket");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                for _ in 0..answers {
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() {
                        return;
                    }
                    if after_go {
                        let mut go = String::new();
                        if reader.read_line(&mut go).is_err() || go != "go\n" {
                            return;
                        }
                    }
                    let _ = (&stream).write_all(format!("pong:{line}").as_bytes());
                }
                // Open until the program closes it, so no hang-up stands in for an answer.
                let _ = std::io::copy(&mut reader, &mut std::io::sink());
            });
        }
    });
    path
}

/// A port that carries a connection to port 7000, or to the Unix path `/echo`, to the echo
/// server, refuses every other with `ECONNREFUSED`, and records each crossing.
#[derive(Clone)]
struct ToEcho {
    server: PathBuf,
    seen: Arc<Mutex<Vec<Crossing>>>,
}

impl Boundary for ToEcho {
    fn decide(&self, crossing: &Crossing) -> Decision {
        self.seen.lock().unwrap().push(crossing.clone());
        let Crossing::Connect { address } = crossing;
        let ours = match address {
            Address::Inet { port, .. } => *port == 7000,
            Address::Unix { path } => path == b"/echo",
        };
        match ours {
            true => Decision::Link(Link::from(
                UnixStream::connect(&self.server).expect("reach the echo server"),
            )),
            false => Decision::Refuse { errno: 111 },
        }
    }
}

fn to_echo(server: &Path) -> ToEcho {
    ToEcho {
        server: server.to_path_buf(),
        seen: Arc::default(),
    }
}

/// Runs the link program with `args`, in a world with `port` if one is given.
fn run(args: &[&str], port: Option<ToEcho>) -> String {
    let mut platform = HvfPlatform::new().expect("the platform");
    let mut argv = vec![b"link".to_vec()];
    argv.extend(args.iter().map(|a| a.as_bytes().to_vec()));
    let mut world = World::new(belljar_testkit::LINK.to_vec())
        .image(image())
        .args(argv);
    if let Some(port) = port {
        world = world.boundary(port);
    }
    let out = platform.run(&world).expect("the world runs");
    let text = String::from_utf8_lossy(&out.output).into_owned();
    assert_eq!(out.status, 0, "{text}");
    text
}

#[test]
fn a_delayed_answer_attributes_the_link_wait_to_just_one_operation() {
    use std::time::Duration;
    let _turn = turn();
    let path = scratch().join("delayed.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert_eq!(line, "ping\n");
        std::thread::sleep(Duration::from_millis(100));
        stream.write_all(b"pong:ping\n").unwrap();
    });
    let mut platform = HvfPlatform::new().unwrap();
    let world = World::new(belljar_testkit::LINK.to_vec())
        .image(image())
        .args(vec![b"link".to_vec(), b"echo".to_vec(), b"7000".to_vec()])
        .boundary(to_echo(&path));
    let (result, report) = platform.observe_run(&world, 22, Duration::MAX);
    let out = result.unwrap();
    server.join().unwrap();
    std::fs::remove_file(path).unwrap();
    assert_eq!(out.status, 0);
    assert_eq!(out.output, b"answer:pong:ping\n");
    assert_eq!(report.operation, 22);
    assert_eq!(report.covered + report.other, report.elapsed);
    assert!(
        report
            .intervals
            .iter()
            .any(|i| i.cause == belljar_hvf::waits::Cause::Link)
    );
    let next = World::new(belljar_testkit::EXIT_STATUS.to_vec()).image(image());
    let (result, report) = platform.observe_run(&next, 23, Duration::MAX);
    result.unwrap();
    assert_eq!(report.operation, 23);
    assert!(report.intervals.is_empty());
}

#[test]
fn a_world_with_no_port_makes_no_socket() {
    let _turn = turn();
    assert_eq!(run(&["socket", "2"], None).trim(), r#"{"result":-13}"#);
    assert_eq!(run(&["socket", "1"], None).trim(), r#"{"result":-13}"#);
}

#[test]
fn replay_checks_the_request_and_never_opens_a_live_connection() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().unwrap();
    let port = to_echo(&echo_server("record.sock"));
    let world = World::new(belljar_testkit::LINK.to_vec())
        .image(image())
        .args(vec![b"link".to_vec(), b"echo".to_vec(), b"7000".to_vec()])
        .boundary(port.clone());
    let (observed, log) = platform.record_boundary(&world).unwrap();
    assert_eq!(observed.output, b"answer:pong:ping\n");
    for _ in 0..2 {
        let out = platform.replay_boundary(&world, &log).unwrap();
        assert_eq!((out.status, &out.output), (0, &observed.output));
    }
    let mut changed = world.clone();
    changed.args[2] = b"7001".to_vec();
    assert!(platform.replay_boundary(&changed, &log).is_err());
    changed.args[1] = b"refused".to_vec();
    changed.args[2] = b"7000".to_vec();
    assert!(platform.replay_boundary(&changed, &log).is_err());
    assert_eq!(port.seen.lock().unwrap().len(), 1);
    assert_eq!(platform.run(&world).unwrap().output, observed.output);
    assert_eq!(port.seen.lock().unwrap().len(), 2);
}

#[test]
fn a_connection_the_port_allows_is_carried_both_ways() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-inet.sock"));
    assert_eq!(
        run(&["echo", "7000"], Some(port.clone())),
        "answer:pong:ping\n"
    );
    let seen = port.seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![Crossing::Connect {
            address: Address::Inet {
                ip: std::net::Ipv4Addr::LOCALHOST.into(),
                port: 7000
            }
        }]
    );
}

#[test]
fn a_unix_socket_path_is_a_crossing_too() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-unix.sock"));
    assert_eq!(run(&["unix", "/echo"], Some(port)), "answer:pong:ping\n");
}

#[test]
fn the_ports_refusal_reaches_connect() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-refused.sock"));
    assert_eq!(
        run(&["refused", "7001"], Some(port)).trim(),
        r#"{"connect":-111}"#
    );
}

#[test]
fn a_non_blocking_link_waits_in_ppoll_until_its_answer_comes() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-poll.sock"));
    assert_eq!(
        run(&["poll", "7000"], Some(port)),
        "{\"early\":-11}\nanswer:pong:ping\n"
    );
}

#[test]
fn an_edge_triggered_epoll_entry_reports_the_answer_once_it_comes() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-epoll.sock"));
    assert_eq!(run(&["epoll", "7000"], Some(port)), "answer:pong:ping\n");
}

#[test]
fn an_edge_triggered_entry_reported_writable_reports_the_answer_that_comes_after() {
    let _turn = turn();
    // The answer comes after the read that finds nothing.
    let port = to_echo(&answer_server("edges.sock", 1, true));
    assert_eq!(run(&["edges", "7000"], Some(port)), "answer:pong:ping\n");
}

#[test]
fn an_edge_triggered_entry_reports_data_that_comes_after_a_short_read() {
    let _turn = turn();
    let port = to_echo(&answer_server("short.sock", 2, false));
    assert_eq!(
        run(&["short", "7000"], Some(port)),
        "answer:pong:ping\nanswer:pong:ping\n"
    );
}

#[test]
fn getpeername_gives_the_address_the_program_connected_to() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-peer.sock"));
    assert_eq!(
        run(&["peer", "7000"], Some(port)).trim(),
        r#"{"peer":7000}"#
    );
}

#[test]
fn a_write_after_shutdown_is_epipe() {
    let _turn = turn();
    let port = to_echo(&echo_server("echo-shut.sock"));
    assert_eq!(
        run(&["shut", "7000"], Some(port)).trim(),
        r#"{"write":-32}"#
    );
}
