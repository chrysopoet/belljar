//! `close_range`: closes or marks a span of descriptors, and refuses a bad span or flag.

mod rig;

use belljar_linux::{Sentry, SliceMemory, errno, nr};
use rig::{Rig, ret};

const F_GETFD: u64 = 1;
const CLOSE_RANGE_UNSHARE: u64 = 1 << 1;
const CLOSE_RANGE_CLOEXEC: u64 = 1 << 2;
const ALL: u64 = 0xFFFF_FFFF;

fn counter(s: &mut Sentry<'_, SliceMemory<'_>>) -> u64 {
    let fd = ret(s, nr::EVENTFD2, [0, 0, 0, 0, 0, 0]);
    assert!(fd >= 0, "a counter opens");
    fd as u64
}

fn is_open(s: &mut Sentry<'_, SliceMemory<'_>>, fd: u64) -> bool {
    ret(s, nr::FCNTL, [fd, F_GETFD, 0, 0, 0, 0]) >= 0
}

fn close_range(s: &mut Sentry<'_, SliceMemory<'_>>, first: u64, last: u64, flags: u64) -> i64 {
    ret(s, nr::CLOSE_RANGE, [first, last, flags, 0, 0, 0])
}

#[test]
fn a_span_closes_every_descriptor_in_it_and_no_other() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let fds: Vec<u64> = (0..5).map(|_| counter(&mut s)).collect();
    assert_eq!(close_range(&mut s, fds[1], fds[3], 0), 0);
    assert!(is_open(&mut s, fds[0]));
    for &fd in &fds[1..4] {
        assert!(!is_open(&mut s, fd), "fd {fd} is inside the span");
    }
    assert!(is_open(&mut s, fds[4]));
    // A hole in the span, and a span of closed descriptors, are not errors.
    assert_eq!(close_range(&mut s, fds[1], fds[3], 0), 0);
}

#[test]
fn the_usual_call_closes_everything_from_a_descriptor_up() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let fds: Vec<u64> = (0..4).map(|_| counter(&mut s)).collect();
    assert_eq!(close_range(&mut s, fds[1], ALL, 0), 0);
    assert!(is_open(&mut s, fds[0]));
    assert!(fds[1..].iter().all(|&fd| !is_open(&mut s, fd)));
}

#[test]
fn the_bounds_are_unsigned_ints_so_the_high_bits_are_dropped() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let a = counter(&mut s);
    let b = counter(&mut s);
    assert_eq!(close_range(&mut s, a, 0xDEAD_BEEF_0000_0000 | ALL, 0), 0);
    assert!(!is_open(&mut s, a) && !is_open(&mut s, b));
}

#[test]
fn the_cloexec_flag_marks_the_span_and_closes_nothing() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let a = counter(&mut s);
    let b = counter(&mut s);
    assert_eq!(ret(&mut s, nr::FCNTL, [a, F_GETFD, 0, 0, 0, 0]), 0);
    assert_eq!(close_range(&mut s, a, a, CLOSE_RANGE_CLOEXEC), 0);
    assert_eq!(ret(&mut s, nr::FCNTL, [a, F_GETFD, 0, 0, 0, 0]), 1);
    assert_eq!(ret(&mut s, nr::FCNTL, [b, F_GETFD, 0, 0, 0, 0]), 0);
}

#[test]
fn the_unshare_flag_is_accepted() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let a = counter(&mut s);
    assert_eq!(close_range(&mut s, a, a, CLOSE_RANGE_UNSHARE), 0);
    assert!(!is_open(&mut s, a));
}

#[test]
fn a_span_backwards_or_an_unknown_flag_is_refused_and_closes_nothing() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let a = counter(&mut s);
    let b = counter(&mut s);
    assert_eq!(close_range(&mut s, b, a, 0), -errno::EINVAL);
    assert_eq!(close_range(&mut s, a, b, 1), -errno::EINVAL);
    assert_eq!(close_range(&mut s, a, b, 1 << 3), -errno::EINVAL);
    assert!(is_open(&mut s, a) && is_open(&mut s, b));
}

#[test]
fn a_span_past_the_table_is_answered_and_closes_nothing() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let a = counter(&mut s);
    assert_eq!(close_range(&mut s, 5000, 6000, 0), 0);
    assert!(is_open(&mut s, a));
}
