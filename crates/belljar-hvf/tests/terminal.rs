//! A terminal the caller gives (ADR hku3): Linux's terminal calls answered on a pseudo-terminal of
//! the host, and signals the caller sends to the world's foreground group. Runs on macOS on Apple
//! silicon. One VM per process, so the tests of this file take turns.

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use belljar::{Platform, Signaller, Streams, TerminalSignal, World};
use belljar_hvf::HvfPlatform;
use belljar_testkit::TTY;

static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[repr(C)]
struct Winsize {
    rows: u16,
    cols: u16,
    x: u16,
    y: u16,
}

unsafe extern "C" {
    fn openpty(
        master: *mut i32,
        slave: *mut i32,
        name: *mut u8,
        termp: *const u8,
        winp: *const Winsize,
    ) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn tcgetattr(fd: i32, t: *mut [u64; 9]) -> i32;
}

const TIOCSWINSZ: u64 = 0x8008_7467;
/// Darwin's `ICANON` and `ECHO`.
const DARWIN_ICANON: u64 = 0x100;
const DARWIN_ECHO: u64 = 0x8;

/// A pseudo-terminal of `rows` and `cols`: its controlling side, and the terminal a world gets.
fn pty(rows: u16, cols: u16) -> (File, OwnedFd) {
    let (mut master, mut slave) = (0, 0);
    let size = Winsize {
        rows,
        cols,
        x: 0,
        y: 0,
    };
    // SAFETY: two descriptors are written, and the size is read.
    let r = unsafe {
        openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    };
    assert_eq!(r, 0, "openpty");
    // SAFETY: both descriptors were just made and are owned here.
    unsafe { (File::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
}

/// Reads what the world writes on the terminal, from its controlling side, until it ends.
fn reader(mut master: File) -> Arc<Mutex<String>> {
    let seen = Arc::new(Mutex::new(String::new()));
    let into = Arc::clone(&seen);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = master.read(&mut buf) {
            let text = String::from_utf8_lossy(&buf[..n]).replace('\r', "");
            into.lock().unwrap().push_str(&text);
        }
    });
    seen
}

fn wait_for(seen: &Mutex<String>, text: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !seen.lock().unwrap().contains(text) {
        assert!(
            Instant::now() < deadline,
            "no {text:?} in {:?}",
            seen.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A sealed image with one file.
fn image() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("bj-terminal-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let path = dir.join("tree.img");
    let mut tree = belljar_testkit::image::FakeTree::new();
    tree.file(b"README.md", b"hello\n");
    std::fs::write(&path, belljar_testkit::image::image_of(&tree, 1)).expect("write image");
    path
}

fn streams_of(slave: &OwnedFd) -> Streams {
    let copy = || slave.try_clone().unwrap();
    Streams::new(copy(), copy()).with_input(copy())
}

#[test]
fn a_programs_terminal_calls_are_answered_on_the_hosts_terminal() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (master, slave) = pty(30, 100);
    let control = master.try_clone().unwrap();
    let seen = reader(master);
    let world = World::new(TTY.to_vec())
        .args(vec![b"/tty".to_vec(), b"attrs".to_vec()])
        .image(image())
        .streams(streams_of(&slave));
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(out.status, 0, "{:?}", seen.lock().unwrap());
    let mut host = [0u64; 9];
    // SAFETY: Darwin's `struct termios` is 72 bytes, the size of `host`.
    assert_eq!(unsafe { tcgetattr(slave.as_raw_fd(), &mut host) }, 0);
    drop((world, slave, control));
    wait_for(&seen, "pgrp");
    let text = seen.lock().unwrap().clone();
    assert!(text.contains("tty\nchr\n30 100\n"), "{text}");
    assert!(text.contains("flags isig icanon echo\n"), "{text}");
    assert!(text.contains("raw isig\n"), "{text}");
    assert!(text.contains("speed 38400\nset2 isig echo\n"), "{text}");
    assert!(text.contains("pgrp 1\n"), "{text}");
    // The host's terminal itself was set raw, then echoing again.
    assert_eq!(host[3] & (DARWIN_ICANON | DARWIN_ECHO), DARWIN_ECHO);
}

#[test]
fn the_callers_interrupt_reaches_a_loop_without_calls() {
    let _turn = turn();
    interrupt_loop(TerminalSignal::Interrupt, 0);
    interrupt_loop(TerminalSignal::Quit, 128 + 3);
}

fn interrupt_loop(signal: TerminalSignal, status: i32) {
    let (master, slave) = pty(24, 80);
    let seen = reader(master);
    let signaller = Signaller::new();
    let cancel = belljar::Cancel::new();
    let world = World::new(TTY.to_vec())
        .args(vec![b"/tty".to_vec(), b"spin".to_vec()])
        .image(image())
        .streams(streams_of(&slave))
        .cancelled_by(&cancel)
        .signalled_by(&signaller);
    let run = std::thread::spawn(move || {
        let mut platform = HvfPlatform::new().expect("the platform");
        platform.run(&world).map(|o| o.status)
    });
    wait_for(&seen, "ready");
    signaller.send(signal);
    let end = Instant::now() + Duration::from_secs(5);
    while !run.is_finished() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
    }
    cancel.cancel();
    assert_eq!(run.join().unwrap(), Ok(status));
}

#[test]
fn signals_the_caller_sends_cut_short_a_wait_on_the_terminal() {
    let _turn = turn();
    let (master, slave) = pty(24, 80);
    let mut keys = master.try_clone().unwrap();
    let seen = reader(master);
    let signaller = Signaller::new();
    let world = World::new(TTY.to_vec())
        .args(vec![b"/tty".to_vec(), b"signal".to_vec()])
        .image(image())
        .streams(streams_of(&slave))
        .signalled_by(&signaller);
    let run = std::thread::spawn(move || {
        let mut platform = HvfPlatform::new().expect("the platform");
        platform.run(&world).map(|o| o.status)
    });
    wait_for(&seen, "ready");
    signaller.send(TerminalSignal::Interrupt);
    wait_for(&seen, "int\n");
    let size = Winsize {
        rows: 40,
        cols: 120,
        x: 0,
        y: 0,
    };
    // SAFETY: the size is read by the call.
    assert_eq!(unsafe { ioctl(keys.as_raw_fd(), TIOCSWINSZ, &size) }, 0);
    signaller.send(TerminalSignal::WindowChanged);
    wait_for(&seen, "winch 40 120\n");
    keys.write_all(b"x\n").unwrap();
    assert_eq!(run.join().unwrap(), Ok(0));
    wait_for(&seen, "byte x");
    drop(slave);
}

/// ADR peee: a program finds its terminal's name as `ttyname` does, `/dev/pts/0`, whose `stat` is
/// its descriptor's, and opens the terminal again as `/dev/tty`.
#[test]
fn a_program_finds_its_terminals_name_and_opens_dev_tty() {
    let _turn = turn();
    let mut platform = HvfPlatform::new().expect("the platform");
    let (master, slave) = pty(24, 80);
    let control = master.try_clone().unwrap();
    let seen = reader(master);
    let world = World::new(TTY.to_vec())
        .args(vec![b"/tty".to_vec(), b"name".to_vec()])
        .image(image())
        .streams(streams_of(&slave));
    let out = platform.run(&world).expect("the world runs");
    assert_eq!(out.status, 0, "{:?}", seen.lock().unwrap());
    drop((world, slave, control));
    wait_for(&seen, "dev tty");
    let text = seen.lock().unwrap().clone();
    assert!(text.contains("/dev/pts/0\ndev tty\n"), "{text}");
}
