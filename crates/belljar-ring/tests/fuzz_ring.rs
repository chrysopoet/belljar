//! Deterministic seeded fuzzing of `belljar-ring` shared memory validation and atomic claim
//! handling over arbitrary untrusted ring words and program ranges.

use std::sync::atomic::{AtomicU64, Ordering};

use belljar_ring::{
    A0, A1, A2, CLAIMED, DONE, MAX_WRITE, NR, PARKED, RESULT, RING, RING_LEN, SEQ, WRITE, Words,
    claim, request, write_call,
};

const WORDS: usize = (RING_LEN / 8) as usize;

struct AtomicRing([AtomicU64; WORDS]);

impl AtomicRing {
    fn from_words(words: [u64; WORDS]) -> Self {
        Self(words.map(AtomicU64::new))
    }
}

impl Words for AtomicRing {
    fn load(&self, offset: u64) -> u64 {
        self.0[(offset / 8) as usize].load(Ordering::SeqCst)
    }

    fn store(&self, offset: u64, value: u64) {
        self.0[(offset / 8) as usize].store(value, Ordering::SeqCst);
    }

    fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64> {
        self.0[(offset / 8) as usize].compare_exchange(
            expect,
            new,
            Ordering::SeqCst,
            Ordering::SeqCst,
        )
    }
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn untrusted_ring_memory_never_panics() {
    let mut state = 0x243f_6a88_85a3_08d3u64;
    let ranges = [
        (0x4020_0000u64, 0x4400_0000u64),
        (0, 0),
        (0x4020_0000, 0x4020_0000),
        (0x4400_0000, 0x4020_0000), // inverted range
        (u64::MAX - 64, u64::MAX),
        (0, u64::MAX),
    ];

    for _ in 0..100_000 {
        let mut words = [0u64; WORDS];
        for w in &mut words {
            *w = match next(&mut state) & 7 {
                0 => WRITE,
                1 => 1,
                2 => 2,
                3 => RING,
                4 => u64::MAX,
                5 => MAX_WRITE + (next(&mut state) & 3),
                _ => next(&mut state),
            };
        }
        let ring = AtomicRing::from_words(words);
        let (nr, fd, buf, len) = request(&ring);
        let range = ranges[(next(&mut state) as usize) % ranges.len()];
        if let Ok(call) = write_call(nr, fd, buf, len, range) {
            assert_eq!(nr, WRITE);
            assert!(call.fd == 1 || call.fd == 2);
            assert!(call.buf >= range.0);
            assert!(call.buf.checked_add(call.len).is_some_and(|e| e <= range.1));
            assert!(call.len <= MAX_WRITE);
        }

        // Exercise claim transitions including wraparound values 0 and u64::MAX.
        let seq = match next(&mut state) & 3 {
            0 => 0,
            1 => 1,
            2 => u64::MAX,
            _ => ring.load(SEQ),
        };
        let claimed = claim(&ring, seq);
        if claimed {
            assert_eq!(ring.load(CLAIMED), seq);
            assert!(!claim(&ring, seq), "same seq cannot be claimed twice");
        }
        // Touch every defined offset to verify alignment and bounds.
        let _ = (
            ring.load(DONE),
            ring.load(NR),
            ring.load(A0),
            ring.load(A1),
            ring.load(A2),
            ring.load(RESULT),
            ring.load(PARKED),
        );
    }
}
