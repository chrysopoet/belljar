//! What a snapshot of a world holds besides its memory, and which of its extents a clone maps
//! where (ADR pn7j). Platform-neutral, so it is tested on every system.
//!
//! A snapshot is a carboy file of extents. Extent 0 holds the reader's [`State`],
//! 1 and 2 hold an optional layer and its paths, and 3 holds the parked workers.
//! Guest addresses name the sentry's block and runs of whole pool blocks.

use crate::layout::{BLOCK, POOL_BASE, REGION_BASE, REGION_SIZE};

/// The name of the extent that holds the [`State`].
pub const STATE: u64 = 0;
/// The ordered worker records, absent for a lone reader.
pub const WORKERS: u64 = 3;
/// The bytes a state starts with: its kind, then its version in the last byte.
const KIND: [u8; 7] = *b"BJSNAP\0";
/// The version of the state's layout. A host that reads the state or the sentry's block in
/// another way raises it.
const VERSION: u8 = 3;
/// The system registers a state keeps, in this order.
pub const SYS: usize = 7;
const LEN: usize = 8 + 32 + 32 + 8 * 7 + 4 + 4 + 31 * 8 + 4 * 8 + SYS * 8 + 32 * 16 + 24;

/// A thread stopped inside a guest wait. Zero mask denotes sleep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Worker {
    pub state: State,
    pub wait: crate::crew::Parked,
}

impl Worker {
    pub const SIZE: usize = LEN + 20;

    pub fn append(&self, out: &mut Vec<u8>) {
        out.extend(self.state.encode());
        out.extend(self.wait.addr.to_le_bytes());
        out.extend(self.wait.mask.to_le_bytes());
        out.extend(self.wait.remaining.to_le_bytes());
    }

    pub fn decode(bytes: &[u8], reader: u32) -> Option<Vec<Self>> {
        let max = poet_vm_linux::MAX_THREADS;
        if bytes.is_empty()
            || bytes.len() > (max - 1) * Self::SIZE
            || !bytes.len().is_multiple_of(Self::SIZE)
        {
            return None;
        }
        let mut seen = [false; poet_vm_linux::MAX_THREADS];
        *seen.get_mut(reader as usize)? = true;
        let mut workers = Vec::new();
        for record in bytes.as_chunks::<{ Self::SIZE }>().0 {
            let state = State::decode(&record[..LEN]).ok()?;
            let used = seen.get_mut(state.slot as usize)?;
            if *used {
                return None;
            }
            *used = true;
            let wait = crate::crew::Parked {
                slot: state.slot,
                addr: u64::from_le_bytes(record[LEN..LEN + 8].try_into().ok()?),
                mask: u32::from_le_bytes(record[LEN + 8..LEN + 12].try_into().ok()?),
                remaining: u64::from_le_bytes(record[LEN + 12..].try_into().ok()?),
            };
            if wait.mask == 0 && wait.addr != 0 {
                return None;
            }
            workers.push(Self { state, wait });
        }
        Some(workers)
    }
}

/// Why the bytes of extent 0 are not a state this platform reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// A state of another version: made by another build of the platform.
    OtherVersion,
    /// Not a state, or a damaged one.
    Damaged,
}

/// The registers of the thread that waited, and what a clone must match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The root digest of the world's image.
    pub image_digest: [u8; 32],
    /// The SHA-256 of the sentry that ran the world, whose code and data are in the snapshot's
    /// sentry block: a clone runs only under the same sentry (ADR pn7j).
    pub sentry_digest: [u8; 32],
    /// The image file's length.
    pub image_len: u64,
    /// The pool the sentry was given, in bytes.
    pub pool_len: u64,
    /// The processor features the program was told of.
    pub hwcap: u64,
    /// The second word of them.
    pub hwcap2: u64,
    /// The system control register every vCPU starts with.
    pub sctlr: u64,
    /// The warm reserve the sentry keeps (in its control block too).
    pub warm_reserve: u64,
    /// The machine's counter when the world waited, which the guest reads as its own: a clone
    /// is refused on a machine whose counter is behind it, as after a restart.
    pub counter: u64,
    /// Generator position and scheduler clock at the read. The guest clock
    /// itself lives in the saved sentry block.
    pub deterministic: Option<(u64, u64)>,
    /// The thread slot of the thread that waited.
    pub slot: u32,
    /// `x0` to `x30` at the forwarded read.
    pub regs: [u64; 31],
    /// The program counter, after the `hvc`.
    pub pc: u64,
    /// The processor state.
    pub cpsr: u64,
    /// The floating-point control register.
    pub fpcr: u64,
    /// The floating-point status register.
    pub fpsr: u64,
    /// `SP_EL0`, `SP_EL1`, `ELR_EL1`, `SPSR_EL1`, `TTBR0_EL1`, `TPIDR_EL0`, `TPIDR_EL1`.
    pub sys: [u64; SYS],
    /// `q0` to `q31`: the program's vector registers, which the sentry never touches.
    pub simd: [[u8; 16]; 32],
}

impl State {
    /// The state as the bytes of extent 0.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(LEN);
        out.extend_from_slice(&KIND);
        out.push(VERSION);
        out.extend_from_slice(&self.image_digest);
        out.extend_from_slice(&self.sentry_digest);
        for w in [
            self.image_len,
            self.pool_len,
            self.hwcap,
            self.hwcap2,
            self.sctlr,
            self.warm_reserve,
            self.counter,
        ] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&self.slot.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        for w in self
            .regs
            .iter()
            .chain([self.pc, self.cpsr, self.fpcr, self.fpsr].iter())
            .chain(self.sys.iter())
        {
            out.extend_from_slice(&w.to_le_bytes());
        }
        for q in &self.simd {
            out.extend_from_slice(q);
        }
        let (position, now) = self.deterministic.unwrap_or_default();
        for value in [u64::from(self.deterministic.is_some()), position, now] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out
    }

    /// Reads a state from the bytes of extent 0, or says why they are not one: a state of another
    /// version is told apart from damage, so the caller knows to make the snapshot again.
    pub fn decode(bytes: &[u8]) -> Result<State, Unread> {
        if bytes.len() < 8 || bytes[..7] != KIND {
            return Err(Unread::Damaged);
        }
        if bytes[7] != VERSION {
            return Err(Unread::OtherVersion);
        }
        Self::fields(bytes).ok_or(Unread::Damaged)
    }

    /// The fields of a state of this version; `None` when the bytes are damaged.
    fn fields(bytes: &[u8]) -> Option<State> {
        if bytes.len() != LEN {
            return None;
        }
        let mut at = 8;
        let mut take = |n: usize| {
            let b = &bytes[at..at + n];
            at += n;
            b
        };
        let image_digest: [u8; 32] = take(32).try_into().ok()?;
        let sentry_digest: [u8; 32] = take(32).try_into().ok()?;
        let mut word = || u64::from_le_bytes(take(8).try_into().expect("8 bytes"));
        let (image_len, pool_len, hwcap, hwcap2, sctlr, warm_reserve, counter) =
            (word(), word(), word(), word(), word(), word(), word());
        let slot = u32::from_le_bytes(take(4).try_into().ok()?);
        if take(4) != [0; 4] {
            return None;
        }
        let mut word = || u64::from_le_bytes(take(8).try_into().expect("8 bytes"));
        let regs: [u64; 31] = std::array::from_fn(|_| word());
        let (pc, cpsr, fpcr, fpsr) = (word(), word(), word(), word());
        let sys: [u64; SYS] = std::array::from_fn(|_| word());
        let simd: [[u8; 16]; 32] = std::array::from_fn(|_| take(16).try_into().expect("16 bytes"));
        let mut word = || u64::from_le_bytes(take(8).try_into().expect("8 bytes"));
        let deterministic = match (word(), word(), word()) {
            (0, 0, 0) => None,
            (1, position, now) => Some((position, now)),
            _ => return None,
        };
        Some(State {
            image_digest,
            sentry_digest,
            image_len,
            pool_len,
            hwcap,
            hwcap2,
            sctlr,
            warm_reserve,
            counter,
            deterministic,
            slot,
            regs,
            pc,
            cpsr,
            fpcr,
            fpsr,
            sys,
            simd,
        })
    }
}

/// The runs of whole pool blocks named in `blocks` (in rising order), as `(first, count)`.
pub fn runs(blocks: &[u64]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for &b in blocks {
        match out.last_mut() {
            Some((first, count)) if *first + *count == b => *count += 1,
            _ => out.push((b, 1)),
        }
    }
    out
}

/// A range a clone maps from the snapshot's file: its guest address, its length, and where its
/// bytes are in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// The guest address: the sentry's block, or a run of pool blocks.
    pub ipa: u64,
    /// Its length, whole blocks.
    pub len: u64,
    /// Where it starts in the file.
    pub offset: u64,
}

/// The ranges a clone maps, from the extents of a snapshot `(name, offset, len)` other than the
/// state, checked against a pool of `pool_len` bytes: the sentry's block first, whole, then runs
/// of whole pool blocks inside the pool. Gives what is wrong when they are not that.
pub fn ranges(
    extents: impl Iterator<Item = (u64, u64, u64)>,
    pool_len: u64,
) -> Result<Vec<Range>, &'static str> {
    let mut out = Vec::new();
    let mut block = false;
    for (name, offset, len) in extents {
        if name == STATE {
            continue;
        }
        if name == REGION_BASE {
            if len != REGION_SIZE {
                return Err("the sentry's block is not whole");
            }
            block = true;
        } else {
            let end = name.checked_add(len).ok_or("a run past the pool")?;
            if name < POOL_BASE || end > POOL_BASE + pool_len {
                return Err("a run outside the pool");
            }
            if name % BLOCK != 0 || len % BLOCK != 0 || len == 0 {
                return Err("a run of the pool that is not whole blocks");
            }
        }
        out.push(Range {
            ipa: name,
            len,
            offset,
        });
    }
    if !block {
        return Err("no sentry's block");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> State {
        State {
            image_digest: [3; 32],
            sentry_digest: [4; 32],
            image_len: 1 << 20,
            pool_len: 8 << 30,
            hwcap: 0xff,
            hwcap2: 7,
            sctlr: 0x30d0_1805,
            warm_reserve: 64 << 20,
            counter: 123_456_789,
            deterministic: Some((0, 17)),
            slot: 2,
            regs: std::array::from_fn(|i| i as u64 * 3),
            pc: 0x4000_1234,
            cpsr: 0x3c5,
            fpcr: 1,
            fpsr: 2,
            sys: std::array::from_fn(|i| 100 + i as u64),
            simd: std::array::from_fn(|i| [i as u8; 16]),
        }
    }

    #[test]
    fn parked_records_reject_duplicate_slots_and_incomplete_waits() {
        let worker = Worker {
            state: state(),
            wait: crate::crew::Parked {
                slot: 2,
                addr: 16,
                mask: 4,
                remaining: 123,
            },
        };
        let mut bytes = vec![];
        worker.append(&mut bytes);
        assert_eq!(Worker::decode(&bytes, 1), Some(vec![worker.clone()]));
        assert!(Worker::decode(&bytes, 2).is_none());
        assert!(Worker::decode(&bytes[1..], 1).is_none());
        worker.append(&mut bytes);
        assert!(Worker::decode(&bytes, 1).is_none());
    }

    #[test]
    fn a_state_reads_back_as_written_and_damage_is_refused() {
        let s = state();
        let bytes = s.encode();
        assert_eq!(bytes.len(), LEN);
        assert_eq!(State::decode(&bytes), Ok(s));
        assert_eq!(State::decode(&bytes[1..]), Err(Unread::Damaged));
        assert_eq!(State::decode(&bytes[..100]), Err(Unread::Damaged));
        let mut other = bytes.clone();
        other[7] = 1;
        assert_eq!(
            State::decode(&other),
            Err(Unread::OtherVersion),
            "a state of the version before, which kept no sentry"
        );
        let mut pad = bytes;
        pad[8 + 32 + 32 + 56 + 4] = 1;
        assert_eq!(
            State::decode(&pad),
            Err(Unread::Damaged),
            "the padding is zero"
        );
    }

    #[test]
    fn dirty_blocks_become_runs() {
        assert_eq!(runs(&[0, 1, 2, 5, 7, 8]), vec![(0, 3), (5, 1), (7, 2)]);
        assert_eq!(runs(&[]), vec![]);
    }

    #[test]
    fn ranges_are_the_whole_block_and_whole_pool_blocks_inside_the_pool() {
        let pool = 16 * BLOCK;
        let ok = [
            (STATE, 16384, 900),
            (REGION_BASE, 32768, REGION_SIZE),
            (POOL_BASE, 32768 + REGION_SIZE, 3 * BLOCK),
        ];
        let got = ranges(ok.into_iter(), pool).expect("a snapshot");
        assert_eq!(got.len(), 2);
        assert_eq!(got[1].len, 3 * BLOCK);
        let bad = |e: &[(u64, u64, u64)]| ranges(e.iter().copied(), pool).unwrap_err();
        assert_eq!(bad(&ok[..1]), "no sentry's block");
        assert_eq!(
            bad(&[ok[1], (POOL_BASE + 15 * BLOCK, 0, 2 * BLOCK)]),
            "a run outside the pool"
        );
        assert_eq!(
            bad(&[ok[1], (POOL_BASE + 4096, 0, BLOCK)]),
            "a run of the pool that is not whole blocks"
        );
        assert_eq!(
            bad(&[(REGION_BASE, 0, 4096)]),
            "the sentry's block is not whole"
        );
        assert_eq!(bad(&[ok[1], (0x1000, 0, BLOCK)]), "a run outside the pool");
        assert_eq!(
            bad(&[ok[1], (u64::MAX - 5, 0, BLOCK)]),
            "a run past the pool"
        );
    }
}
