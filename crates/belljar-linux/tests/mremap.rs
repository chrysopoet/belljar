//! `mremap`, as glibc's `realloc` calls it for a large block: the block grows, moving with its
//! bytes when it must, and the calls belljar does not support are refused with their own errno.

mod rig;

use belljar_linux::{Memory, errno, nr};
use rig::*;

const ANON: u64 = 0x22; // MAP_PRIVATE | MAP_ANONYMOUS
const MAYMOVE: u64 = 1;

#[test]
fn a_block_grows_and_moves_with_its_bytes() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let block = ret(&mut s, nr::MMAP, [0, 33 * 4096, 3, ANON, u64::MAX, 0]) as u64;
    // A mapping after it, so it cannot grow where it is (mappings are placed from the top down).
    let _ = ret(&mut s, nr::MMAP, [0, 4096, 3, ANON, u64::MAX, 0]);
    let bytes: Vec<u8> = (0..33 * 4096).map(|i| (i % 253) as u8).collect();
    s.memory_mut()
        .bytes_mut(block, bytes.len())
        .unwrap()
        .copy_from_slice(&bytes);
    let grown = ret(
        &mut s,
        nr::MREMAP,
        [block, 33 * 4096, 300 * 4096, MAYMOVE, 0, 0],
    ) as u64;
    assert!(grown > 0 && grown.is_multiple_of(4096), "{grown:#x}");
    assert_eq!(s.memory().bytes(grown, bytes.len()).unwrap(), &bytes[..]);
    assert_eq!(
        ret(&mut s, nr::MUNMAP, [grown, 300 * 4096, 0, 0, 0, 0]),
        0,
        "the new range is one mapping"
    );
    assert_eq!(
        ret(&mut s, nr::MREMAP, [grown, 4096, 2 * 4096, MAYMOVE, 0, 0]),
        -errno::EFAULT,
        "and gone"
    );
}

#[test]
fn a_block_that_cannot_move_is_enomem_and_the_unsupported_flags_enosys() {
    let mut rig = Rig::new();
    let mut s = rig.sentry();
    let block = ret(&mut s, nr::MMAP, [0, 2 * 4096, 3, ANON, u64::MAX, 0]) as u64;
    let _ = ret(&mut s, nr::MMAP, [0, 4096, 3, ANON, u64::MAX, 0]);
    let mut call = |a: [u64; 4]| ret(&mut s, nr::MREMAP, [a[0], a[1], a[2], a[3], 0, 0]);
    // The first mapping is at the top of the window: it cannot grow where it is.
    assert_eq!(call([block, 2 * 4096, 4 * 4096, 0]), -errno::ENOMEM);
    assert_eq!(
        call([block, 2 * 4096, 4096, 0]),
        block as i64,
        "shrinking stays"
    );
    assert_eq!(call([block, 4096, 2 * 4096, MAYMOVE | 2]), -errno::ENOSYS);
    assert_eq!(call([block, 4096, 4096, MAYMOVE | 4]), -errno::ENOSYS);
    assert_eq!(call([block + 1, 4096, 4096, 0]), -errno::EINVAL);
}
