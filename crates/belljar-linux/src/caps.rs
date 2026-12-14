//! The optional processor features a world tells its programs of: `AT_HWCAP`, `AT_HWCAP2` and the
//! `Features` line of `/proc/cpuinfo`, worked out from the vCPU's ID registers by Linux's rules.
//!
//! Only the features a program uses with no help from the kernel are told: instructions that run
//! at EL0 as they are. A feature that needs the kernel (pointer authentication's keys, BTI's page
//! bits, MTE's tags, SVE's and SME's state, the CPUID emulation, a bit of `PSTATE` such as DIT or
//! SSBS, the event stream, MOPS's fix-up) is never told, whatever the vCPU has (ADR as6z).

/// The vCPU's ID registers the features are read from, as the vCPU reports them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdRegisters {
    /// `ID_AA64PFR0_EL1`: floating point and Advanced SIMD.
    pub pfr0: u64,
    /// `ID_AA64ISAR0_EL1`: the crypto, CRC, atomic and dot-product instructions.
    pub isar0: u64,
    /// `ID_AA64ISAR1_EL1`: JSCVT, FCMA, LRCPC, DPB, FRINT, SB, BF16, DGH and I8MM.
    pub isar1: u64,
}

/// `AT_HWCAP` and `AT_HWCAP2`, in Linux's bits.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    /// `AT_HWCAP`.
    pub hwcap: u64,
    /// `AT_HWCAP2`.
    pub hwcap2: u64,
}

/// Which register a row reads.
#[derive(Clone, Copy)]
enum Reg {
    Pfr0,
    Isar0,
    Isar1,
}

/// One feature: its name in `/proc/cpuinfo`, its word (0 for `AT_HWCAP`, 1 for `AT_HWCAP2`) and
/// bit, and the 4-bit field that gives it, with the least value. A signed field (floating point
/// and Advanced SIMD) reads 0xF for "absent".
struct Row {
    name: &'static str,
    word: u8,
    bit: u8,
    reg: Reg,
    shift: u8,
    min: u8,
    signed: bool,
}

const fn row(name: &'static str, word: u8, bit: u8, reg: Reg, shift: u8, min: u8) -> Row {
    Row {
        name,
        word,
        bit,
        reg,
        shift,
        min,
        signed: false,
    }
}

const fn signed(name: &'static str, bit: u8, shift: u8, min: u8) -> Row {
    Row {
        name,
        word: 0,
        bit,
        reg: Reg::Pfr0,
        shift,
        min,
        signed: true,
    }
}

/// The features told, in the order of their bits: `AT_HWCAP`'s, then `AT_HWCAP2`'s, which is the
/// order of `/proc/cpuinfo`'s `Features` line. Linux's `arm64_elf_hwcaps`, for these rows.
const ROWS: [Row; 31] = [
    signed("fp", 0, 16, 0),
    signed("asimd", 1, 20, 0),
    row("aes", 0, 3, Reg::Isar0, 4, 1),
    row("pmull", 0, 4, Reg::Isar0, 4, 2),
    row("sha1", 0, 5, Reg::Isar0, 8, 1),
    row("sha2", 0, 6, Reg::Isar0, 12, 1),
    row("crc32", 0, 7, Reg::Isar0, 16, 1),
    row("atomics", 0, 8, Reg::Isar0, 20, 2),
    signed("fphp", 9, 16, 1),
    signed("asimdhp", 10, 20, 1),
    row("asimdrdm", 0, 12, Reg::Isar0, 28, 1),
    row("jscvt", 0, 13, Reg::Isar1, 12, 1),
    row("fcma", 0, 14, Reg::Isar1, 16, 1),
    row("lrcpc", 0, 15, Reg::Isar1, 20, 1),
    row("dcpop", 0, 16, Reg::Isar1, 0, 1),
    row("sha3", 0, 17, Reg::Isar0, 32, 1),
    row("sm3", 0, 18, Reg::Isar0, 36, 1),
    row("sm4", 0, 19, Reg::Isar0, 40, 1),
    row("asimddp", 0, 20, Reg::Isar0, 44, 1),
    row("sha512", 0, 21, Reg::Isar0, 12, 2),
    row("asimdfhm", 0, 23, Reg::Isar0, 48, 1),
    row("ilrcpc", 0, 26, Reg::Isar1, 20, 2),
    row("flagm", 0, 27, Reg::Isar0, 52, 1),
    row("sb", 0, 29, Reg::Isar1, 36, 1),
    row("dcpodp", 1, 0, Reg::Isar1, 0, 2),
    row("flagm2", 1, 7, Reg::Isar0, 52, 2),
    row("frint", 1, 8, Reg::Isar1, 32, 1),
    row("i8mm", 1, 13, Reg::Isar1, 52, 1),
    row("bf16", 1, 14, Reg::Isar1, 44, 1),
    row("dgh", 1, 15, Reg::Isar1, 48, 1),
    row("rng", 1, 16, Reg::Isar0, 60, 1),
];

impl Row {
    fn holds(&self, ids: &IdRegisters) -> bool {
        let reg = match self.reg {
            Reg::Pfr0 => ids.pfr0,
            Reg::Isar0 => ids.isar0,
            Reg::Isar1 => ids.isar1,
        };
        let field = ((reg >> self.shift) & 0xf) as u8;
        if self.signed {
            // 0xF is -1: absent. 0 is the feature, 1 adds half precision.
            field != 0xf && field >= self.min
        } else {
            field >= self.min
        }
    }
}

impl Caps {
    /// The features a program is told of, for a vCPU with these ID registers.
    pub fn from_ids(ids: &IdRegisters) -> Caps {
        let mut caps = Caps::default();
        for r in ROWS.iter() {
            if r.holds(ids) {
                let word = if r.word == 0 {
                    &mut caps.hwcap
                } else {
                    &mut caps.hwcap2
                };
                *word |= 1 << r.bit;
            }
        }
        caps
    }

    /// The names of the features told, in `/proc/cpuinfo`'s order.
    pub fn names(&self) -> impl Iterator<Item = &'static str> + '_ {
        ROWS.iter().filter_map(move |r| {
            let word = if r.word == 0 { self.hwcap } else { self.hwcap2 };
            (word & (1 << r.bit) != 0).then_some(r.name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    /// A field of `value` at `shift`.
    fn f(shift: u8, value: u64) -> u64 {
        value << shift
    }

    #[test]
    fn no_feature_is_told_for_a_vcpu_without_floating_point() {
        let ids = IdRegisters {
            pfr0: f(16, 0xf) | f(20, 0xf),
            isar0: 0,
            isar1: 0,
        };
        assert_eq!(Caps::from_ids(&ids), Caps::default());
        assert_eq!(Caps::from_ids(&ids).names().count(), 0);
    }

    #[test]
    fn fields_give_linux_bits_with_their_least_values() {
        // FP and AdvSIMD with half precision; AES with PMULL; SHA2 with SHA512; LSE atomics.
        let ids = IdRegisters {
            pfr0: f(16, 1) | f(20, 1),
            isar0: f(4, 2) | f(12, 2) | f(20, 2),
            isar1: 2 | f(20, 2),
        };
        let caps = Caps::from_ids(&ids);
        let bits = [0, 1, 3, 4, 6, 8, 9, 10, 15, 16, 21, 26];
        assert_eq!(caps.hwcap, bits.iter().map(|b| 1u64 << b).sum::<u64>());
        assert_eq!(caps.hwcap2, 1, "dcpodp from DPB 2");
    }

    #[test]
    fn a_field_below_its_least_value_tells_nothing() {
        // Atomic 1 is not LSE; AES 1 has no PMULL; FP 0 has no half precision.
        let ids = IdRegisters {
            pfr0: f(16, 0) | f(20, 0),
            isar0: f(20, 1) | f(4, 1),
            isar1: 0,
        };
        let names: Vec<_> = Caps::from_ids(&ids).names().collect();
        assert_eq!(names, ["fp", "asimd", "aes"]);
    }

    #[test]
    fn features_that_need_the_kernel_are_never_told() {
        // Every field of the three registers at its largest value.
        let ids = IdRegisters {
            pfr0: !(f(16, 0xf) | f(20, 0xf)) | f(16, 1) | f(20, 1),
            isar0: u64::MAX,
            isar1: u64::MAX,
        };
        let caps = Caps::from_ids(&ids);
        // EVTSTRM 2, CPUID 11, SVE 22, DIT 24, USCAT 25, SSBS 28, PACA 30, PACG 31.
        for bit in [2, 11, 22, 24, 25, 28, 30, 31] {
            assert_eq!(caps.hwcap & (1 << bit), 0, "AT_HWCAP bit {bit}");
        }
        // SVE2 and its extensions 1 to 6 and 9 to 12, BTI 17, MTE 18, ECV 19, SME 23, and above.
        let told2: u64 = [0, 7, 8, 13, 14, 15, 16].iter().map(|b| 1u64 << b).sum();
        assert_eq!(caps.hwcap2, told2);
    }

    #[test]
    fn names_follow_the_order_of_the_bits() {
        let ids = IdRegisters {
            pfr0: f(16, 1) | f(20, 1),
            isar0: u64::MAX,
            isar1: u64::MAX,
        };
        let caps = Caps::from_ids(&ids);
        let order: Vec<(u8, u8)> = ROWS.iter().map(|r| (r.word, r.bit)).collect();
        let mut sorted = order.clone();
        sorted.sort_unstable();
        assert_eq!(order, sorted);
        assert_eq!(caps.names().count(), ROWS.len());
    }
}
