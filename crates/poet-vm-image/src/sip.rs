//! SipHash-1-3, keyed, written in pieces: the hash of the path index (ADR k7qa)
//! and of a path a read set records as missing (decision 10).
//!
//! It is fed in pieces so that a folder's path, `/` and a name hash as their concatenation, with no
//! buffer to join them.

/// A SipHash-1-3 state that takes bytes in pieces.
#[derive(Clone, Copy)]
pub(crate) struct Sip {
    v0: u64,
    v1: u64,
    v2: u64,
    v3: u64,
    tail: u64,
    ntail: usize,
    length: usize,
}

/// The key of a hash that a read set records for a path that was not found. It is fixed, not the
/// image's, so a miss can be checked against a later image of the same folder.
pub(crate) const MISS_KEY: [u8; 16] = *b"carboy-miss-key1";

impl Sip {
    /// A state keyed with `key`.
    pub(crate) fn new(key: &[u8; 16]) -> Sip {
        let mut k0 = [0u8; 8];
        let mut k1 = [0u8; 8];
        k0.copy_from_slice(&key[..8]);
        k1.copy_from_slice(&key[8..]);
        let k0 = u64::from_le_bytes(k0);
        let k1 = u64::from_le_bytes(k1);
        Sip {
            v0: k0 ^ 0x736f_6d65_7073_6575,
            v1: k1 ^ 0x646f_7261_6e64_6f6d,
            v2: k0 ^ 0x6c79_6765_6e65_7261,
            v3: k1 ^ 0x7465_6462_7974_6573,
            tail: 0,
            ntail: 0,
            length: 0,
        }
    }

    #[inline]
    fn round(&mut self) {
        self.v0 = self.v0.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(13);
        self.v1 ^= self.v0;
        self.v0 = self.v0.rotate_left(32);
        self.v2 = self.v2.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(16);
        self.v3 ^= self.v2;
        self.v0 = self.v0.wrapping_add(self.v3);
        self.v3 = self.v3.rotate_left(21);
        self.v3 ^= self.v0;
        self.v2 = self.v2.wrapping_add(self.v1);
        self.v1 = self.v1.rotate_left(17);
        self.v1 ^= self.v2;
        self.v2 = self.v2.rotate_left(32);
    }

    #[inline]
    fn compress(&mut self, m: u64) {
        self.v3 ^= m;
        self.round();
        self.v0 ^= m;
    }

    /// Adds `bytes`.
    pub(crate) fn write(&mut self, mut bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len());
        if self.ntail != 0 {
            while self.ntail < 8 {
                let Some((&b, rest)) = bytes.split_first() else {
                    return;
                };
                self.tail |= (b as u64) << (8 * self.ntail);
                self.ntail += 1;
                bytes = rest;
            }
            let m = self.tail;
            self.compress(m);
            self.tail = 0;
            self.ntail = 0;
        }
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.compress(u64::from_le_bytes(*word));
        }
        for (i, &b) in rest.iter().enumerate() {
            self.tail |= (b as u64) << (8 * i);
        }
        self.ntail = rest.len();
    }

    /// The hash of every byte written.
    pub(crate) fn finish(mut self) -> u64 {
        let b = ((self.length as u64 & 0xff) << 56) | self.tail;
        self.compress(b);
        self.v2 ^= 0xff;
        self.round();
        self.round();
        self.round();
        self.v0 ^ self.v1 ^ self.v2 ^ self.v3
    }
}

/// The SipHash-1-3 of the concatenation of `parts`, keyed with `key`.
#[inline]
pub(crate) fn hash(key: &[u8; 16], parts: &[&[u8]]) -> u64 {
    if let [one] = parts {
        return hash_one(key, one);
    }
    let mut sip = Sip::new(key);
    for part in parts {
        sip.write(part);
    }
    sip.finish()
}

/// The SipHash-1-3 of one slice: the path index's lookup of a whole path, with no state for pieces.
#[inline]
fn hash_one(key: &[u8; 16], bytes: &[u8]) -> u64 {
    let mut sip = Sip::new(key);
    let (words, rest) = bytes.as_chunks::<8>();
    for word in words {
        sip.compress(u64::from_le_bytes(*word));
    }
    let mut last = [0u8; 8];
    last[..rest.len()].copy_from_slice(rest);
    last[7] = bytes.len() as u8;
    sip.compress(u64::from_le_bytes(last));
    sip.v2 ^= 0xff;
    sip.round();
    sip.round();
    sip.round();
    sip.v0 ^ sip.v1 ^ sip.v2 ^ sip.v3
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::hash::Hasher;

    fn reference(key: &[u8; 16], bytes: &[u8]) -> u64 {
        let mut h = siphasher::sip::SipHasher13::new_with_key(key);
        h.write(bytes);
        h.finish()
    }

    #[test]
    fn equals_the_reference_for_every_length_and_split() {
        let key = *b"0123456789abcdef";
        let data: [u8; 40] = core::array::from_fn(|i| (i * 37 + 11) as u8);
        for len in 0..data.len() {
            let whole = reference(&key, &data[..len]);
            for split in 0..=len {
                let (a, b) = data[..len].split_at(split);
                assert_eq!(hash(&key, &[a, b]), whole, "len {len} split {split}");
            }
            let bytes: [&[u8]; 3] = [
                &data[..len / 3],
                &data[len / 3..len / 2],
                &data[len / 2..len],
            ];
            assert_eq!(hash(&key, &bytes), whole);
            assert_eq!(hash(&key, &[&data[..len]]), whole);
        }
    }
}
