//! `mincore`: every page of a mapped range is resident, and the errors Linux gives.

mod rig;

use poet_vm_linux::{Memory, Sentry, SliceMemory, errno, nr};
use rig::*;

type S<'a> = Sentry<'a, SliceMemory<'a>>;

const ANON: u64 = 0x22; // MAP_PRIVATE | MAP_ANONYMOUS

#[test]
fn every_page_of_a_mapping_reads_as_resident_touched_or_not() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let map = ret(&mut s, nr::MMAP, [0, 5 * 4096, 3, ANON, u64::MAX, 0]) as u64;
    let vec = ret(&mut s, nr::MMAP, [0, 4096, 3, ANON, u64::MAX, 0]) as u64;
    s.memory_mut().bytes_mut(vec, 8).unwrap().fill(0xee);
    // A length that ends inside a page counts that page.
    assert_eq!(
        ret(&mut s, nr::MINCORE, [map, 4 * 4096 + 1, vec, 0, 0, 0]),
        0
    );
    assert_eq!(s.memory().bytes(vec, 6).unwrap(), &[1, 1, 1, 1, 1, 0xee]);
    assert_eq!(
        ret(&mut s, nr::MINCORE, [map, 0, vec, 0, 0, 0]),
        0,
        "an empty range"
    );
}

#[test]
fn the_break_and_the_stack_are_mapped_too() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let vec = ret(&mut s, nr::MMAP, [0, 4096, 3, ANON, u64::MAX, 0]) as u64;
    let brk = ret(&mut s, nr::BRK, [0, 0, 0, 0, 0, 0]) as u64;
    assert!(ret(&mut s, nr::BRK, [brk + 8192, 0, 0, 0, 0, 0]) as u64 >= brk + 8192);
    assert_eq!(ret(&mut s, nr::MINCORE, [brk, 8192, vec, 0, 0, 0]), 0);
    assert_eq!(s.memory().bytes(vec, 2).unwrap(), &[1, 1]);
}

#[test]
fn an_address_off_a_page_an_unmapped_page_and_a_bad_vector_are_refused() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let map = ret(&mut s, nr::MMAP, [0, 2 * 4096, 3, ANON, u64::MAX, 0]) as u64;
    let vec = ret(&mut s, nr::MMAP, [0, 4096, 3, ANON, u64::MAX, 0]) as u64;
    let call = |s: &mut S<'_>, a: [u64; 3]| ret(s, nr::MINCORE, [a[0], a[1], a[2], 0, 0, 0]);
    assert_eq!(call(&mut s, [map + 1, 4096, vec]), -errno::EINVAL);
    // The range runs past the mapping's end into a page that is not mapped.
    assert_eq!(ret(&mut s, nr::MUNMAP, [map + 4096, 4096, 0, 0, 0, 0]), 0);
    assert_eq!(call(&mut s, [map, 2 * 4096, vec]), -errno::ENOMEM);
    assert_eq!(call(&mut s, [map, u64::MAX, vec]), -errno::ENOMEM);
    assert_eq!(call(&mut s, [map, 4096, 0]), -errno::EFAULT);
}
