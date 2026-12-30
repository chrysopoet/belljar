#![no_main]

use std::sync::atomic::{AtomicU64, Ordering};

use belljar_ring::{RING_LEN, Words, claim, request, write_call};
use libfuzzer_sys::fuzz_target;

const WORDS: usize = (RING_LEN / 8) as usize;

struct AtomicRing([AtomicU64; WORDS]);

impl Words for AtomicRing {
    fn load(&self, offset: u64) -> u64 {
        let idx = (offset / 8) as usize;
        if idx < self.0.len() {
            self.0[idx].load(Ordering::SeqCst)
        } else {
            0
        }
    }

    fn store(&self, offset: u64, value: u64) {
        let idx = (offset / 8) as usize;
        if idx < self.0.len() {
            self.0[idx].store(value, Ordering::SeqCst);
        }
    }

    fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64> {
        let idx = (offset / 8) as usize;
        if idx < self.0.len() {
            self.0[idx].compare_exchange(expect, new, Ordering::SeqCst, Ordering::SeqCst)
        } else {
            Err(0)
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let ring = AtomicRing(core::array::from_fn(|i| {
        let off = i * 8;
        let word = data
            .get(off..off + 8)
            .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
            .unwrap_or(0);
        AtomicU64::new(word)
    }));
    let (nr, fd, buf, len) = request(&ring);
    let program = (0x4020_0000u64, 0x4400_0000u64);
    if let Ok(call) = write_call(nr, fd, buf, len, program) {
        assert_eq!(nr, belljar_ring::WRITE);
        assert!(call.fd == 1 || call.fd == 2);
        assert!(call.buf >= program.0);
        assert!(call.buf.checked_add(call.len).is_some_and(|e| e <= program.1));
        assert!(call.len <= belljar_ring::MAX_WRITE);
    }
    let seq = ring.load(belljar_ring::SEQ);
    if claim(&ring, seq) {
        assert!(!claim(&ring, seq));
    }
});
