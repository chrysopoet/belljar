//! The ring of belljar's host crossings (ADR 0018, ADR 0021): the one layout that the sentry and
//! the host share, the claim rule that makes each request answered once, and the checks of a
//! write request. It is `no_std` and allocates nothing, so the guest's sentry and the host use the
//! same code.
//!
//! The ring is one page of words in the sentry's block, which the program cannot reach. The
//! sentry writes a request and its `seq`; the host, or the sentry itself on the fallback, claims
//! it by compare-and-swap of `claimed` from `seq - 1` to `seq`; the answer is in `result`, and
//! `done` gets `seq` last.
//!
//! # Start here
//!
//! ```
//! use belljar_ring::{claim, Words, WRITE, RING};
//! # struct Mem(std::sync::Mutex<[u64; 16]>);
//! # impl Words for Mem {
//! #     fn load(&self, off: u64) -> u64 { self.0.lock().unwrap()[(off / 8) as usize] }
//! #     fn store(&self, off: u64, v: u64) { self.0.lock().unwrap()[(off / 8) as usize] = v; }
//! #     fn compare_exchange(&self, off: u64, expect: u64, new: u64) -> Result<u64, u64> {
//! #         let mut m = self.0.lock().unwrap();
//! #         let at = &mut m[(off / 8) as usize];
//! #         if *at == expect { *at = new; Ok(expect) } else { Err(*at) }
//! #     }
//! # }
//! let mem = Mem(std::sync::Mutex::new([0; 16]));
//! mem.store(belljar_ring::NR, WRITE);
//! assert!(claim(&mem, 1), "the first request is claimed once");
//! assert!(!claim(&mem, 1), "and not again");
//! assert_eq!(RING, 0x4010_0400);
//! ```

#![cfg_attr(not(test), no_std)]
#![warn(missing_docs)]

/// The ring's address: in the sentry's block, after the result block (`0x4010_0100`), so the
/// program, which has no access to the block, cannot forge a request.
pub const RING: u64 = 0x4010_0400;
/// The words the ring holds: nine, of 8 bytes each. A ring is this many bytes at `RING`.
pub const RING_LEN: u64 = 72;
/// The sequence number the sentry set for the request (written last by the sentry).
pub const SEQ: u64 = 0;
/// The sequence number of the last answered request (written last by the answerer).
pub const DONE: u64 = 8;
/// The system call number of the request.
pub const NR: u64 = 16;
/// The first argument: the descriptor of a write.
pub const A0: u64 = 24;
/// The second argument: the buffer's address.
pub const A1: u64 = 32;
/// The third argument: the buffer's length.
pub const A2: u64 = 40;
/// The sequence number of the request that was claimed last.
pub const CLAIMED: u64 = 48;
/// The answer of the request in `done`: the bytes written, or a negative error number.
pub const RESULT: u64 = 56;
/// 1 while the host's thread is parked and does not serve the ring.
pub const PARKED: u64 = 64;

/// The control block's flag that turns the ring on for a world: 1 on, 0 off (the default).
pub const CONTROL_RING_ON: u64 = 0x4010_0030;

/// The system call number of `write` on aarch64 Linux.
pub const WRITE: u64 = 64;
/// The largest write the ring carries: a request above it goes the ordinary way.
pub const MAX_WRITE: u64 = 1 << 20;
/// The error number an answer carries when the request could not be served (`EIO`).
pub const EIO: i64 = -5;

/// Why a request is not served through the ring. Each is a constant identity: a caller matches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The system call is not one the ring carries (only `write` is).
    NotAWrite {
        /// The number the request has.
        nr: u64,
    },
    /// The descriptor is not 1 or 2.
    BadDescriptor {
        /// The descriptor the request has.
        fd: u64,
    },
    /// The buffer is not in the program's memory, or its length overflows, or it is too long.
    BadBuffer {
        /// The buffer's address.
        addr: u64,
        /// The buffer's length.
        len: u64,
    },
}

/// The words of a ring, as the sentry and the host read and write them. Each word is an 8-byte
/// value at a byte offset from `RING`. Both implementations use atomic accesses; `load` and
/// `store` are sequentially consistent, so the order of a request's words and its `seq` holds on
/// both sides.
pub trait Words {
    /// Reads the word at `offset`.
    fn load(&self, offset: u64) -> u64;
    /// Writes the word at `offset`.
    fn store(&self, offset: u64, value: u64);
    /// Replaces the word at `offset` with `new` if it is `expect`. Gives the old value in both
    /// cases: `Ok` when it was replaced, `Err` with the value found when it was not.
    fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64>;
}

/// Claims the request `seq` for whoever calls: true for the one caller that moves `claimed` from
/// `seq - 1` to `seq`. The answerer serves a request only after it has claimed it, so each request
/// is answered once (ADR 0017, the claim rule).
pub fn claim<W: Words>(words: &W, seq: u64) -> bool {
    words
        .compare_exchange(CLAIMED, seq.wrapping_sub(1), seq)
        .is_ok()
}

/// A write the ring carries, checked: its descriptor and its buffer lie in the program's memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteCall {
    /// The descriptor, 1 or 2.
    pub fd: u64,
    /// The buffer's address, in the program's memory.
    pub buf: u64,
    /// The buffer's length.
    pub len: u64,
}

/// Checks a write request as the answerer reads it. `program` is the program's memory, from its
/// first address up to its end.
pub fn write_call(
    nr: u64,
    fd: u64,
    buf: u64,
    len: u64,
    program: (u64, u64),
) -> Result<WriteCall, Error> {
    if nr != WRITE {
        return Err(Error::NotAWrite { nr });
    }
    if fd != 1 && fd != 2 {
        return Err(Error::BadDescriptor { fd });
    }
    let end = buf.checked_add(len);
    let inside = buf >= program.0 && end.is_some_and(|e| e <= program.1);
    if !inside || len > MAX_WRITE {
        return Err(Error::BadBuffer { addr: buf, len });
    }
    Ok(WriteCall { fd, buf, len })
}

/// Reads the request in the ring: its number, descriptor, buffer and length, as the answerer sees
/// them. The answerer checks them with [`write_call`].
pub fn request<W: Words>(words: &W) -> (u64, u64, u64, u64) {
    (
        words.load(NR),
        words.load(A0),
        words.load(A1),
        words.load(A2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// A ring in memory, for the tests: a word per offset.
    struct Mem(Mutex<[u64; 16]>);

    impl Mem {
        fn new() -> Mem {
            Mem(Mutex::new([0; 16]))
        }
    }

    impl Words for Mem {
        fn load(&self, offset: u64) -> u64 {
            self.0.lock().unwrap()[(offset / 8) as usize]
        }
        fn store(&self, offset: u64, value: u64) {
            self.0.lock().unwrap()[(offset / 8) as usize] = value;
        }
        fn compare_exchange(&self, offset: u64, expect: u64, new: u64) -> Result<u64, u64> {
            let mut m = self.0.lock().unwrap();
            let at = &mut m[(offset / 8) as usize];
            if *at == expect {
                *at = new;
                Ok(expect)
            } else {
                Err(*at)
            }
        }
    }

    const PROGRAM: (u64, u64) = (0x4020_0000, 0x4400_0000);

    #[test]
    fn the_layout_is_one_page_of_nine_words_in_the_sentrys_block() {
        assert_eq!(RING, 0x4010_0400);
        assert_eq!(RING_LEN, 9 * 8);
        // The sentry's block is the first 2 MiB of the region; the program starts at 0x4020_0000.
        const _: () = assert!(RING >= 0x4010_0000 && RING + RING_LEN <= 0x4020_0000);
        assert!(!(PROGRAM.0..PROGRAM.1).contains(&RING));
        // Every word is distinct and inside the ring.
        let words = [SEQ, DONE, NR, A0, A1, A2, CLAIMED, RESULT, PARKED];
        for (i, w) in words.iter().enumerate() {
            assert!(*w < RING_LEN && w % 8 == 0);
            assert!(!words[..i].contains(w));
        }
        const _: () = assert!(CONTROL_RING_ON >= 0x4010_0000 && CONTROL_RING_ON < RING);
    }

    #[test]
    fn a_request_is_claimed_once() {
        let mem = Mem::new();
        assert!(claim(&mem, 1));
        assert!(!claim(&mem, 1), "a second claim of the same request fails");
        assert!(claim(&mem, 2), "the next request is claimed");
        assert!(!claim(&mem, 1), "an old request cannot be claimed again");
    }

    #[test]
    fn a_write_to_one_or_two_in_the_program_is_carried() {
        let c = write_call(WRITE, 1, 0x4020_1000, 8, PROGRAM).unwrap();
        assert_eq!(
            c,
            WriteCall {
                fd: 1,
                buf: 0x4020_1000,
                len: 8
            }
        );
        assert!(
            write_call(WRITE, 2, 0x4020_1000, 0, PROGRAM).is_ok(),
            "an empty write is a write"
        );
    }

    #[test]
    fn a_request_outside_the_ring_carries_is_refused_not_guessed() {
        assert_eq!(
            write_call(63, 1, 0x4020_1000, 8, PROGRAM),
            Err(Error::NotAWrite { nr: 63 })
        );
        assert_eq!(
            write_call(WRITE, 0, 0x4020_1000, 8, PROGRAM),
            Err(Error::BadDescriptor { fd: 0 })
        );
        assert_eq!(
            write_call(WRITE, 3, 0x4020_1000, 8, PROGRAM),
            Err(Error::BadDescriptor { fd: 3 })
        );
        // The sentry's block is not the program's.
        assert_eq!(
            write_call(WRITE, 1, RING, 8, PROGRAM),
            Err(Error::BadBuffer { addr: RING, len: 8 })
        );
        // A buffer that runs past the program's end, or whose end overflows.
        assert!(write_call(WRITE, 1, PROGRAM.1 - 4, 8, PROGRAM).is_err());
        assert!(write_call(WRITE, 1, u64::MAX - 2, 8, PROGRAM).is_err());
        assert!(write_call(WRITE, 1, 0x4020_1000, MAX_WRITE + 1, (0, u64::MAX)).is_err());
    }

    /// A small deterministic generator, so the property test is seeded and needs no crate.
    fn next(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    #[test]
    fn any_request_is_either_carried_or_refused_and_never_panics() {
        let mut s = 0x9e37_79b9_7f4a_7c15u64;
        for _ in 0..200_000 {
            let r = next(&mut s);
            let nr = if r & 1 == 0 { WRITE } else { r >> 3 };
            let fd = match (r >> 8) & 3 {
                0 => 1,
                1 => 2,
                _ => next(&mut s),
            };
            let buf = match (r >> 12) & 3 {
                0 => next(&mut s),
                1 => PROGRAM.0 + (next(&mut s) % (PROGRAM.1 - PROGRAM.0)),
                2 => u64::MAX - (next(&mut s) % 64),
                _ => RING,
            };
            let len = match (r >> 16) & 3 {
                0 => next(&mut s),
                1 => next(&mut s) % 4096,
                _ => MAX_WRITE + (next(&mut s) % 4),
            };
            if let Ok(c) = write_call(nr, fd, buf, len, PROGRAM) {
                // A carried call is inside the program and within the limit, always.
                assert_eq!(nr, WRITE);
                assert!(c.fd == 1 || c.fd == 2);
                assert!(c.buf >= PROGRAM.0 && c.buf + c.len <= PROGRAM.1);
                assert!(c.len <= MAX_WRITE);
            }
        }
    }

    #[test]
    fn a_request_is_read_as_the_sentry_wrote_it() {
        let mem = Mem::new();
        mem.store(NR, WRITE);
        mem.store(A0, 2);
        mem.store(A1, 0x4020_1000);
        mem.store(A2, 16);
        assert_eq!(request(&mem), (WRITE, 2, 0x4020_1000, 16));
    }

    #[test]
    fn concurrent_claims_give_each_request_to_one_answerer() {
        // Eight threads race to claim each of 2,000 requests in turn: exactly one wins each.
        let mem = std::sync::Arc::new(Mem::new());
        let wins = std::sync::Arc::new(Mutex::new(vec![0u32; 2001]));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let mem = mem.clone();
                let wins = wins.clone();
                std::thread::spawn(move || {
                    for seq in 1..=2000u64 {
                        loop {
                            if claim(&*mem, seq) {
                                wins.lock().unwrap()[seq as usize] += 1;
                                break;
                            }
                            if mem.load(CLAIMED) >= seq {
                                break;
                            }
                            std::hint::spin_loop();
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let wins = wins.lock().unwrap();
        assert!(
            wins[1..].iter().all(|&n| n == 1),
            "every request is claimed exactly once"
        );
    }
}
