//! The path indexes and entry-number tables of ADR 0004's second sitting: which hash, whether a
//! slot holds a tag, whether a lookup can continue from a folder's hash state, and what a table
//! from entry number to row costs.

use std::hash::Hasher;
use std::path::Path;

use siphasher::sip::SipHasher13;

use carboy_spike_0::{Image, Kind};

/// The key of the keyed hash. The real format draws one for each image when it is packed.
pub const KEY: (u64, u64) = (0x5d1c_8e4f_a3b2_9061, 0x0f7e_c2a9_4b13_d85e);

/// FNV-1a, unkeyed: the hash of the first sitting.
pub fn fnv(path: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in path {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// SipHash-1-3 with [`KEY`]. Its state is a value of fixed size that can continue.
pub fn sip_state() -> SipHasher13 {
    SipHasher13::new_with_keys(KEY.0, KEY.1)
}

/// SipHash-1-3 of a whole path.
pub fn sip(path: &[u8]) -> u64 {
    let mut h = sip_state();
    h.write(path);
    h.finish()
}

/// Which hash a table uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hash {
    /// [`fnv`].
    Fnv,
    /// [`sip`].
    Sip,
}

impl Hash {
    /// The hash of `path`.
    pub fn of(self, path: &[u8]) -> u64 {
        match self {
            Hash::Fnv => fnv(path),
            Hash::Sip => sip(path),
        }
    }
}

const EMPTY32: u32 = u32::MAX;
const EMPTY64: u64 = u64::MAX;

/// An open-addressing table of paths holding rows, with a power-of-two number of slots, at least
/// twice the entries, probed linearly.
pub enum Table {
    /// A slot is the row alone; every probe compares the path.
    Plain {
        hash: Hash,
        slots: Vec<u32>,
        mask: usize,
    },
    /// A slot is the high 32 bits of the hash and the row; a probe compares the path only when
    /// the tags are equal.
    Tagged {
        hash: Hash,
        slots: Vec<u64>,
        mask: usize,
    },
}

/// How long the probes of a table are, over every entry it holds.
#[derive(Debug, Clone, Copy, Default)]
pub struct Probes {
    pub mean: f64,
    pub max: u64,
}

fn size_for(n: usize) -> usize {
    (2 * n).next_power_of_two().max(2)
}

impl Table {
    /// Builds the table of every entry of `img`.
    pub fn build(img: &Image, hash: Hash, tagged: bool) -> Table {
        let n = img.len();
        let size = size_for(n);
        let mask = size - 1;
        if tagged {
            let mut slots = vec![EMPTY64; size];
            for i in 0..n {
                let h = hash.of(img.path(i));
                let mut at = h as usize & mask;
                while slots[at] != EMPTY64 {
                    at = (at + 1) & mask;
                }
                slots[at] = (h >> 32) << 32 | i as u64;
            }
            Table::Tagged { hash, slots, mask }
        } else {
            let mut slots = vec![EMPTY32; size];
            for i in 0..n {
                let mut at = hash.of(img.path(i)) as usize & mask;
                while slots[at] != EMPTY32 {
                    at = (at + 1) & mask;
                }
                slots[at] = i as u32;
            }
            Table::Plain { hash, slots, mask }
        }
    }

    /// Finds `path`.
    pub fn find(&self, img: &Image, path: &[u8]) -> Option<usize> {
        match self {
            Table::Plain { hash, .. } | Table::Tagged { hash, .. } => {
                self.find_hashed(img, path, hash.of(path))
            }
        }
    }

    /// Finds `path`, whose hash the caller has already worked out.
    pub fn find_hashed(&self, img: &Image, path: &[u8], h: u64) -> Option<usize> {
        match self {
            Table::Plain { slots, mask, .. } => {
                let mut at = h as usize & mask;
                loop {
                    let e = slots[at];
                    if e == EMPTY32 {
                        return None;
                    }
                    if img.path(e as usize) == path {
                        return Some(e as usize);
                    }
                    at = (at + 1) & mask;
                }
            }
            Table::Tagged { slots, mask, .. } => find_tagged(slots, *mask, img, path, h),
        }
    }

    /// The probe lengths: for each entry, how many slots its lookup reads.
    pub fn probes(&self, img: &Image) -> Probes {
        let (hash, mask, occupied): (Hash, usize, Vec<usize>) = match self {
            Table::Plain { hash, slots, mask } => (
                *hash,
                *mask,
                slots
                    .iter()
                    .map(|&s| if s == EMPTY32 { usize::MAX } else { s as usize })
                    .collect(),
            ),
            Table::Tagged { hash, slots, mask } => (
                *hash,
                *mask,
                slots
                    .iter()
                    .map(|&s| {
                        if s == EMPTY64 {
                            usize::MAX
                        } else {
                            (s & 0xffff_ffff) as usize
                        }
                    })
                    .collect(),
            ),
        };
        let (mut sum, mut max) = (0u64, 0u64);
        for (at, &row) in occupied.iter().enumerate() {
            if row == usize::MAX {
                continue;
            }
            let home = hash.of(img.path(row)) as usize & mask;
            let len = ((at + mask + 1 - home) & mask) as u64 + 1;
            sum += len;
            max = max.max(len);
        }
        Probes {
            mean: sum as f64 / img.len().max(1) as f64,
            max,
        }
    }

    /// The tagged table as bytes, for a file another process maps: the mask, then the slots, all
    /// little-endian.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let Table::Tagged { slots, mask, .. } = self else {
            return None;
        };
        let mut out = Vec::with_capacity(8 + slots.len() * 8);
        out.extend_from_slice(&(*mask as u64).to_le_bytes());
        for s in slots {
            out.extend_from_slice(&s.to_le_bytes());
        }
        Some(out)
    }
}

/// A lookup in a tagged table held as slots, in memory or mapped.
pub fn find_tagged(slots: &[u64], mask: usize, img: &Image, path: &[u8], h: u64) -> Option<usize> {
    let tag = h >> 32;
    let mut at = h as usize & mask;
    loop {
        let s = slots[at];
        if s == EMPTY64 {
            return None;
        }
        if s >> 32 == tag {
            let e = (s & 0xffff_ffff) as usize;
            if img.path(e) == path {
                return Some(e);
            }
        }
        at = (at + 1) & mask;
    }
}

/// The SipHash state of each folder's path followed by `/`, and of the root, for a lookup that
/// continues from it with a name alone.
pub struct FolderStates {
    states: Vec<SipHasher13>,
}

impl FolderStates {
    /// The state of every folder of `img`.
    pub fn build(img: &Image) -> FolderStates {
        let n = img.len();
        let mut states = Vec::with_capacity(n + 1);
        for i in 0..n {
            let mut h = sip_state();
            if img.entry(i).kind == Kind::Dir {
                h.write(img.path(i));
                h.write(b"/");
            }
            states.push(h);
        }
        states.push(sip_state());
        FolderStates { states }
    }

    /// The hash of the path of `name` inside `dir` (`None` is the root), from the folder's state.
    pub fn hash_in(&self, img: &Image, dir: Option<usize>, name: &[u8]) -> u64 {
        let mut h = self.states[dir.unwrap_or(img.len())];
        h.write(name);
        h.finish()
    }
}

/// How entry numbers are laid over rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    /// A number is its row: the first sitting's `byid4`, with a table that maps each to itself.
    Ordered,
    /// Every other number is unused: the highest number is twice the count.
    Gaps,
    /// A random permutation: the numbers of one folder are scattered.
    Shuffled,
}

/// The two tables an image stores: each row's entry number, and each number's row.
pub struct Numbers {
    pub row_to_num: Vec<u32>,
    pub num_to_row: Vec<u32>,
}

impl Numbers {
    /// The tables for `n` rows.
    pub fn build(n: usize, how: Numbering) -> Numbers {
        let row_to_num: Vec<u32> = match how {
            Numbering::Ordered => (0..n as u32).collect(),
            Numbering::Gaps => (0..n as u32).map(|r| 2 * r + 1).collect(),
            Numbering::Shuffled => {
                let mut v: Vec<u32> = (0..n as u32).collect();
                let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
                for i in (1..n).rev() {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    v.swap(i, (x % (i as u64 + 1)) as usize);
                }
                v
            }
        };
        let highest = row_to_num
            .iter()
            .copied()
            .max()
            .map_or(0, |m| m as usize + 1);
        let mut num_to_row = vec![u32::MAX; highest];
        for (r, &num) in row_to_num.iter().enumerate() {
            num_to_row[num as usize] = r as u32;
        }
        Numbers {
            row_to_num,
            num_to_row,
        }
    }

    /// One past the highest number: what the read set is sized by.
    pub fn highest(&self) -> usize {
        self.num_to_row.len()
    }
}

/// Makes a tree of `files` files of 64 bytes: `collide` of them in folder `flood`, named so that
/// FNV-1a sends every one to the same slot of the table the image will have, and the rest 100 to
/// a folder. Returns the slot count the names were made for.
pub fn make_flood(root: &Path, files: usize, collide: usize) -> std::io::Result<usize> {
    let rest = files - collide;
    let dirs = rest.div_ceil(100) + 1;
    let size = size_for(files + dirs);
    let mask = (size - 1) as u64;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let names: Vec<String> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|t| {
                s.spawn(move || {
                    let mut found = Vec::new();
                    let want = collide.div_ceil(threads);
                    let mut i = t as u64;
                    while found.len() < want {
                        let name = format!("c{i:x}");
                        let mut p = b"flood/".to_vec();
                        p.extend_from_slice(name.as_bytes());
                        if fnv(&p) & mask == 0 {
                            found.push(name);
                        }
                        i += threads as u64;
                    }
                    found
                })
            })
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("search thread"))
            .take(collide)
            .collect()
    });
    let body = [b'x'; 64];
    std::fs::create_dir_all(root.join("flood"))?;
    for n in &names {
        std::fs::write(root.join("flood").join(n), body)?;
    }
    for i in 0..rest {
        let d = root.join(format!("d{:04}", i / 100));
        if i % 100 == 0 {
            std::fs::create_dir_all(&d)?;
        }
        std::fs::write(d.join(format!("f{:03}.txt", i % 100)), body)?;
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hash_continued_from_a_folder_state_equals_the_whole_paths() {
        let mut h = sip_state();
        h.write(b"a/deep");
        h.write(b"/");
        let mut g = h;
        g.write(b"y.txt");
        assert_eq!(g.finish(), sip(b"a/deep/y.txt"));
    }

    #[test]
    fn every_numbering_maps_back_to_its_row() {
        for how in [Numbering::Ordered, Numbering::Gaps, Numbering::Shuffled] {
            let n = Numbers::build(1000, how);
            for (r, &num) in n.row_to_num.iter().enumerate() {
                assert_eq!(n.num_to_row[num as usize] as usize, r, "{how:?}");
            }
        }
        assert_eq!(Numbers::build(1000, Numbering::Gaps).highest(), 2000);
    }
}
