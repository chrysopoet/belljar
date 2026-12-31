//! The reader of a file of extents on damaged and generated heads: whatever the bytes, it answers
//! with a value and never panics, and every extent it gives lies inside the file (ADR eqpx).
//! cargo-fuzz is not installed on the developer's machine, so this is the fuzz test. A short run
//! is in the normal suite; the long one is ignored and runs in the local 30-minute group.

use poet_vm_image::extents::{self, Extents, HEADER, Hasher, ROW};

/// A small generator with a fixed seed, so every run sees the same cases.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// A valid head of `count` extents of generated lengths, and its file length.
fn head(rng: &mut Rng, count: usize) -> (Vec<u8>, u64) {
    let mut name = 0u64;
    let rows: Vec<(u64, u64)> = (0..count)
        .map(|_| {
            name += 1 + rng.next() % 1000;
            (name, rng.next() % (1 << 22))
        })
        .collect();
    let mut out = vec![0u8; HEADER + count * ROW];
    let len = extents::write_head(&mut out, &rows, &[7; 32]).expect("a layout");
    (out, len)
}

fn read(head: &[u8], file_len: u64) {
    let Ok(len) = extents::head_len(head) else {
        return;
    };
    let Some(head) = head.get(..len) else {
        return;
    };
    let Ok(view) = Extents::open(head, file_len) else {
        return;
    };
    let mut last_end = 0;
    for e in view.iter() {
        assert!(e.offset >= last_end, "extents do not overlap");
        assert!(e.offset + e.len <= file_len, "an extent lies in the file");
        last_end = e.offset + e.len;
        assert_eq!(view.find(e.name), Some(e));
    }
    let mut h = Hasher::new(head);
    h.update(&[1, 2, 3]);
    let _ = h.finish();
}

fn run(cases: u64) {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for case in 0..cases {
        let count = (rng.next() % 40) as usize;
        let (mut bytes, mut len) = head(&mut rng, count);
        match case % 4 {
            // A byte changed.
            0 => {
                let at = (rng.next() as usize) % bytes.len();
                bytes[at] ^= 1 << (rng.next() % 8);
            }
            // A word replaced, such as a count or a length.
            1 => {
                let at = (rng.next() as usize) % (bytes.len() - 7);
                bytes[at..at + 8].copy_from_slice(&rng.next().to_le_bytes());
            }
            // Cut short.
            2 => bytes.truncate((rng.next() as usize) % bytes.len()),
            // Random bytes after the magic, and a random file length.
            _ => {
                bytes[8..].iter_mut().for_each(|b| *b = rng.next() as u8);
                len = rng.next();
            }
        }
        read(&bytes, len);
    }
}

#[test]
fn damaged_heads_are_answered_without_a_panic() {
    run(20_000);
}

#[test]
#[ignore = "long: the local 30-minute group"]
fn damaged_heads_are_answered_without_a_panic_long() {
    run(5_000_000);
}
