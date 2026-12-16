//! A snapshot file as a platform saw it when it checked it whole or wrote it (ADR a9w2), so that
//! another platform, in another process, can start a clone from it without reading it again.

use std::fmt;
use std::str::FromStr;

/// The identity of a snapshot file when a platform last checked its digest, or wrote it: seven
/// words that change whenever the file is written, replaced or changed in place, such as its
/// device, inode, length and change times. Each platform says which words it uses.
///
/// Given to a clone with [`crate::World::checked`], it spares a platform that has not seen the
/// file the read of all of it: a platform that finds the file's identity equal to it starts the
/// clone without the digest check, and one that finds it changed checks the file whole, as it
/// would with none. The digest guards against damage, not against whoever can write the file, who
/// can write a matching digest too, so a value made by hand trusts no more than the file itself.
///
/// Its text form, from [`fmt::Display`] and [`FromStr`], is the seven words in hexadecimal joined
/// by `-`, for a caller that passes it to another process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Checked {
    words: [u64; 7],
}

impl Checked {
    /// The identity made of `words`, in the platform's order.
    pub fn from_words(words: [u64; 7]) -> Checked {
        Checked { words }
    }

    /// The words of the identity, in the platform's order.
    pub fn words(&self) -> [u64; 7] {
        self.words
    }
}

impl fmt::Display for Checked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, w) in self.words.iter().enumerate() {
            if i > 0 {
                f.write_str("-")?;
            }
            write!(f, "{w:x}")?;
        }
        Ok(())
    }
}

/// A text that is not the form of a [`Checked`]: seven hexadecimal words of at most 16 digits,
/// joined by `-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedParseError;

impl fmt::Display for CheckedParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not seven hexadecimal words joined by `-`")
    }
}

impl std::error::Error for CheckedParseError {}

impl FromStr for Checked {
    type Err = CheckedParseError;

    fn from_str(text: &str) -> Result<Checked, CheckedParseError> {
        let mut words = [0u64; 7];
        let mut parts = text.split('-');
        for w in &mut words {
            let part = parts.next().ok_or(CheckedParseError)?;
            if part.is_empty() || part.len() > 16 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(CheckedParseError);
            }
            *w = u64::from_str_radix(part, 16).map_err(|_| CheckedParseError)?;
        }
        if parts.next().is_some() {
            return Err(CheckedParseError);
        }
        Ok(Checked { words })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Words from a fixed generator, for the properties below: the same every run.
    fn words(seed: &mut u64) -> [u64; 7] {
        let mut out = [0u64; 7];
        for w in &mut out {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            // Small and large values both, so short and full-width words are tried.
            *w = *seed >> (*seed % 64);
        }
        out
    }

    #[test]
    fn the_text_form_reads_back_as_the_same_identity_for_many_values() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..10_000 {
            let checked = Checked::from_words(words(&mut seed));
            assert_eq!(checked.to_string().parse::<Checked>(), Ok(checked));
        }
        let edge = Checked::from_words([0, u64::MAX, 1, 0, 0, 0, u64::MAX]);
        assert_eq!(
            edge.to_string(),
            "0-ffffffffffffffff-1-0-0-0-ffffffffffffffff"
        );
        assert_eq!(edge.to_string().parse::<Checked>(), Ok(edge));
    }

    #[test]
    fn a_mutated_text_is_refused_or_reads_back_as_itself() {
        // The text comes from another process: every string of the form's characters, valid or
        // not, is refused or gives an identity whose text form reads back the same.
        let alphabet = b"0123456789abcdefABg- +";
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        for _ in 0..20_000 {
            let mut next = || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed
            };
            let len = (next() % 48) as usize;
            let text: String = (0..len)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize] as char)
                .collect();
            if let Ok(checked) = text.parse::<Checked>() {
                assert_eq!(
                    checked.to_string().parse::<Checked>(),
                    Ok(checked),
                    "{text:?}"
                );
            }
        }
    }

    #[test]
    fn a_text_of_another_form_is_refused() {
        for text in [
            "",
            "1-2-3-4-5-6",
            "1-2-3-4-5-6-7-8",
            "1-2-3-4-5-6-",
            "-1-2-3-4-5-6",
            "1-2-3-4-5-6-g",
            "1-2-3-4-5-6-+7",
            "1-2-3-4-5-6-10000000000000000",
            "1 -2-3-4-5-6-7",
            "1--3-4-5-6-7",
        ] {
            assert_eq!(text.parse::<Checked>(), Err(CheckedParseError), "{text:?}");
        }
    }
}
