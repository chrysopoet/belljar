//! A terminal the caller gives (ADR hku3): its calls go to the host, the foreground group is the
//! sentry's, and a signal from outside goes to that group. The memory is one slice with no host;
//! that the host answers on a terminal of its own is tested there.

mod rig;

use std::sync::atomic::{AtomicU64, Ordering};

use belljar_linux::{Memory, nr};
use rig::*;

const TCGETS: u64 = 0x5401;
const TIOCGPGRP: u64 = 0x540f;
const TIOCSPGRP: u64 = 0x5410;
const TIOCSCTTY: u64 = 0x540e;
const ENOTTY: i64 = 25;
const EPERM: i64 = 1;
const ENOSYS: i64 = 38;
const S_IFMT: u32 = 0o170000;

#[test]
fn a_terminal_link_sends_its_calls_to_the_host_and_keeps_the_foreground_group() {
    let mut rig = Rig::new();
    let stat = rig.put(&[0; 128]);
    let word = rig.put(&[0; 4]);
    let other = rig.put(&77i32.to_le_bytes());
    let first = rig.put(&1i32.to_le_bytes());
    let mut s = rig.sentry();
    s.on_thread(0);
    // Descriptor 0 is a terminal, 1 a pipe.
    s.with_standard_links(0b011, 0, 0b001);
    assert_eq!(ret(&mut s, nr::FSTAT, [0, stat, 0, 0, 0, 0]), 0);
    let mode = u32::from_le_bytes(s.memory().bytes(stat + 16, 4).unwrap().try_into().unwrap());
    assert_eq!(mode & S_IFMT, 0o020000, "a terminal is a character device");
    // The terminal's settings are the host's: this memory has no host.
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TCGETS, stat, 0, 0, 0]), -ENOSYS);
    assert_eq!(ret(&mut s, nr::IOCTL, [1, TCGETS, stat, 0, 0, 0]), -ENOTTY);
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCSCTTY, 0, 0, 0, 0]), 0);
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCGPGRP, word, 0, 0, 0]), 0);
    assert_eq!(s.memory().bytes(word, 4).unwrap(), 1i32.to_le_bytes());
    assert_eq!(
        ret(&mut s, nr::IOCTL, [0, TIOCSPGRP, other, 0, 0, 0]),
        -EPERM
    );
    assert_eq!(ret(&mut s, nr::IOCTL, [0, TIOCSPGRP, first, 0, 0, 0]), 0);
}

#[test]
fn a_signal_from_outside_goes_to_the_foreground_group_at_the_next_call() {
    let word = AtomicU64::new(0);
    let mut rig = Rig::new();
    let mut s = rig.sentry().with_outside_word(&word);
    s.on_thread(0);
    assert_eq!(ret(&mut s, nr::GETPID, [0; 6]), 1);
    assert!(!s.signal_due());
    word.fetch_or(1 << 2, Ordering::AcqRel);
    ret(&mut s, nr::GETPID, [0; 6]);
    assert_eq!(word.load(Ordering::Acquire), 0, "the signal was taken");
    assert!(
        s.signal_due(),
        "SIGINT is due to the foreground group's process"
    );
}
