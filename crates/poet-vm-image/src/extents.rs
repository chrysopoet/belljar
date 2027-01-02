//! A file of extents: named runs of bytes, each on a 16 KiB boundary so a reader can map it, with
//! one SHA-256 over them all.
//!
//! `poet-vm-image` stores and names the bytes, and knows nothing of what they mean: a name is a number its
//! caller chooses, such as the address the bytes came from. The layout is fixed by the header's
//! count and the table's lengths, so a reader checks it with arithmetic and trusts no stored
//! offset, as it does an image's.
//!
//! ```text
//! 0      header, 64 bytes: magic, version, count, file length, digest
//! 64     table, 16 bytes a row: name, length; names in rising order
//! P      the first extent, at the first 16 KiB boundary after the table
//! ...    each next extent at the first 16 KiB boundary after the one before
//! ```
//!
//! The digest is the SHA-256 of a domain line, the header without its digest, the table and every
//! extent's bytes in order. Reading needs no standard library and allocates nothing; the digest
//! needs the `std` feature.

use core::fmt;

use crate::format::PAGE;

/// The bytes a file of extents starts with.
pub const MAGIC: [u8; 8] = *b"POETVMXT";
/// The version of the layout this poet-vm reads and writes.
pub const VERSION: u32 = 1;
/// The header's length.
pub const HEADER: usize = 64;
/// A row of the table: the name and the length, 8 bytes each.
pub const ROW: usize = 16;
/// The most extents a file holds: its table then fits in 1 MiB.
pub const MAX_EXTENTS: u64 = 1 << 16;
/// The line the digest starts with, so it is never the digest of other bytes of poet-vm.
#[cfg(feature = "std")]
const DOMAIN: &[u8] = b"poet-vm extents 1\n";

/// What is wrong with a file of extents. Each has a constant identity, its variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtentsError {
    /// The bytes do not start with the magic of a file of extents.
    NotExtents,
    /// The file is of a version this poet-vm does not read.
    UnsupportedVersion {
        /// The version in the file.
        found: u32,
    },
    /// The header or the table is cut short, or a field outside the layout is not zero.
    Damaged,
    /// More extents than [`MAX_EXTENTS`], or more than a file's length can hold.
    TooMany,
    /// The names are not in strictly rising order, so one name may name two extents.
    Order,
    /// The file's length is not the one the layout gives.
    Length {
        /// The length the layout gives.
        expected: u64,
        /// The file's length.
        found: u64,
    },
    /// The bytes do not have the digest the header names.
    Digest,
}

impl fmt::Display for ExtentsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExtentsError::NotExtents => write!(f, "not a poet-vm file of extents"),
            ExtentsError::UnsupportedVersion { found } => {
                write!(f, "a file of extents of version {found}, not {VERSION}")
            }
            ExtentsError::Damaged => write!(f, "the header or the table of extents is damaged"),
            ExtentsError::TooMany => write!(f, "more extents than a file of extents holds"),
            ExtentsError::Order => write!(f, "the names of the extents are not in rising order"),
            ExtentsError::Length { expected, found } => write!(
                f,
                "the file of extents is {found} bytes, and its layout gives {expected}"
            ),
            ExtentsError::Digest => write!(f, "the extents do not have their digest"),
        }
    }
}

/// One extent: its name, and where its bytes are in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    /// The caller's name for it.
    pub name: u64,
    /// Where its bytes start in the file: a multiple of 16 KiB.
    pub offset: u64,
    /// How many bytes it holds.
    pub len: u64,
}

fn word(b: &[u8], at: usize) -> u64 {
    let mut w = [0u8; 8];
    w.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(w)
}

fn round_page(n: u64) -> Option<u64> {
    n.checked_add(PAGE - 1).map(|n| n / PAGE * PAGE)
}

/// Where the first extent starts for a table of `count` rows.
pub fn data_start(count: u64) -> Option<u64> {
    round_page(count.checked_mul(ROW as u64)?.checked_add(HEADER as u64)?)
}

/// The header's and the table's length, in bytes, read from the header's count: how much of the
/// file a reader gives [`Extents::open`]. `head` holds at least the header.
pub fn head_len(head: &[u8]) -> Result<usize, ExtentsError> {
    if head.len() < HEADER {
        return Err(ExtentsError::Damaged);
    }
    if head[..8] != MAGIC {
        return Err(ExtentsError::NotExtents);
    }
    let count = word(head, 16);
    if count > MAX_EXTENTS {
        return Err(ExtentsError::TooMany);
    }
    Ok(HEADER + count as usize * ROW)
}

/// The offsets of extents of these lengths, in order, and the file's length: the layout a writer
/// follows and a reader checks.
pub fn layout(lens: impl Iterator<Item = u64> + Clone) -> Result<(u64, u64), ExtentsError> {
    let count = lens.clone().count() as u64;
    if count > MAX_EXTENTS {
        return Err(ExtentsError::TooMany);
    }
    let mut at = data_start(count).ok_or(ExtentsError::TooMany)?;
    let first = at;
    for len in lens {
        at = at
            .checked_add(len)
            .and_then(round_page)
            .ok_or(ExtentsError::TooMany)?;
    }
    Ok((first, at))
}

/// Writes the header and the table for `rows` (name and length, names in rising order) into
/// `out`, which holds [`HEADER`] plus [`ROW`] bytes for each row, with `digest`. Gives the file's
/// length.
pub fn write_head(
    out: &mut [u8],
    rows: &[(u64, u64)],
    digest: &[u8; 32],
) -> Result<u64, ExtentsError> {
    if rows.windows(2).any(|w| w[0].0 >= w[1].0) {
        return Err(ExtentsError::Order);
    }
    let (_, file_len) = layout(rows.iter().map(|r| r.1))?;
    let need = HEADER + rows.len() * ROW;
    if out.len() < need {
        return Err(ExtentsError::Damaged);
    }
    let out = &mut out[..need];
    out.fill(0);
    out[..8].copy_from_slice(&MAGIC);
    out[8..12].copy_from_slice(&VERSION.to_le_bytes());
    out[16..24].copy_from_slice(&(rows.len() as u64).to_le_bytes());
    out[24..32].copy_from_slice(&file_len.to_le_bytes());
    out[32..64].copy_from_slice(digest);
    for (i, (name, len)) in rows.iter().enumerate() {
        let at = HEADER + i * ROW;
        out[at..at + 8].copy_from_slice(&name.to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&len.to_le_bytes());
    }
    Ok(file_len)
}

/// The header and the table of a file of extents, checked.
#[derive(Debug, Clone, Copy)]
pub struct Extents<'a> {
    table: &'a [u8],
    first: u64,
    file_len: u64,
    digest: [u8; 32],
}

impl<'a> Extents<'a> {
    /// Checks the header and the table in `head` (at least [`head_len`] bytes of the file's start)
    /// against a file of `file_len` bytes: the magic, the version, the count, the names' order,
    /// and the length the layout gives. It does not read the extents, so it does not check the
    /// digest: [`Hasher`] does, over the whole file.
    pub fn open(head: &'a [u8], file_len: u64) -> Result<Extents<'a>, ExtentsError> {
        let len = head_len(head)?;
        if head.len() < len {
            return Err(ExtentsError::Damaged);
        }
        let version = u32::from_le_bytes([head[8], head[9], head[10], head[11]]);
        if version != VERSION {
            return Err(ExtentsError::UnsupportedVersion { found: version });
        }
        if head[12..16] != [0; 4] {
            return Err(ExtentsError::Damaged);
        }
        let table = &head[HEADER..len];
        let names = table.as_chunks::<ROW>().0.iter().map(|r| word(r, 0));
        if names.clone().zip(names.skip(1)).any(|(a, b)| a >= b) {
            return Err(ExtentsError::Order);
        }
        let (first, expected) = layout(table.as_chunks::<ROW>().0.iter().map(|r| word(r, 8)))?;
        let stated = word(head, 24);
        if stated != expected {
            return Err(ExtentsError::Damaged);
        }
        if file_len != expected {
            return Err(ExtentsError::Length {
                expected,
                found: file_len,
            });
        }
        let mut digest = [0u8; 32];
        digest.copy_from_slice(&head[32..64]);
        Ok(Extents {
            table,
            first,
            file_len,
            digest,
        })
    }

    /// The number of extents.
    pub fn len(&self) -> usize {
        self.table.len() / ROW
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.table.is_empty()
    }

    /// The file's length.
    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    /// The digest the header names.
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// Every extent, in the order of their names, which is the order of their bytes.
    pub fn iter(&self) -> impl Iterator<Item = Extent> + 'a {
        let mut at = self.first;
        self.table.as_chunks::<ROW>().0.iter().map(move |r| {
            let e = Extent {
                name: word(r, 0),
                offset: at,
                len: word(r, 8),
            };
            // The layout was checked at the open: this neither overflows nor passes the file.
            at = (at + e.len).div_ceil(PAGE) * PAGE;
            e
        })
    }

    /// The extent named `name`, if there is one.
    pub fn find(&self, name: u64) -> Option<Extent> {
        self.iter().find(|e| e.name == name)
    }
}

/// The digest of a file of extents, fed its parts in order: the head (the header and the table),
/// then every extent's bytes. The header's own digest field is left out.
#[cfg(feature = "std")]
pub struct Hasher(sha2::Sha256);

#[cfg(feature = "std")]
impl Hasher {
    /// Starts the digest with the head of the file: its header and table.
    pub fn new(head: &[u8]) -> Hasher {
        use sha2::Digest;
        let mut h = sha2::Sha256::new();
        h.update(DOMAIN);
        h.update(&head[..head.len().min(32)]);
        if head.len() > HEADER {
            h.update(&head[HEADER..]);
        }
        Hasher(h)
    }

    /// Adds the next bytes of the extents, in order.
    pub fn update(&mut self, bytes: &[u8]) {
        use sha2::Digest;
        self.0.update(bytes);
    }

    /// The digest.
    pub fn finish(self) -> [u8; 32] {
        use sha2::Digest;
        self.0.finalize().into()
    }
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    /// A whole file of extents in memory, as the writer lays it out.
    fn file_of(extents: &[(u64, &[u8])]) -> Vec<u8> {
        let rows: Vec<(u64, u64)> = extents.iter().map(|(n, b)| (*n, b.len() as u64)).collect();
        let mut head = vec![0u8; HEADER + rows.len() * ROW];
        let len = write_head(&mut head, &rows, &[0; 32]).expect("a layout");
        let mut h = Hasher::new(&head);
        for (_, b) in extents {
            h.update(b);
        }
        let digest = h.finish();
        write_head(&mut head, &rows, &digest).expect("a layout");
        let mut file = vec![0u8; len as usize];
        file[..head.len()].copy_from_slice(&head);
        let view = Extents::open(&head, len).expect("opens");
        for (e, (_, b)) in view.iter().zip(extents) {
            file[e.offset as usize..e.offset as usize + b.len()].copy_from_slice(b);
        }
        file
    }

    fn check(file: &[u8]) -> Result<[u8; 32], ExtentsError> {
        let len = head_len(file)?;
        let view = Extents::open(
            file.get(..len).ok_or(ExtentsError::Damaged)?,
            file.len() as u64,
        )?;
        let mut h = Hasher::new(&file[..len]);
        for e in view.iter() {
            h.update(&file[e.offset as usize..(e.offset + e.len) as usize]);
        }
        let got = h.finish();
        if got == view.digest() {
            Ok(got)
        } else {
            Err(ExtentsError::Digest)
        }
    }

    #[test]
    fn extents_are_laid_out_on_page_boundaries_and_found_by_name() {
        let a = vec![1u8; 100];
        let b = vec![2u8; PAGE as usize + 1];
        let file = file_of(&[(7, &a), (0x8_0000_0000, &b), (u64::MAX, &[])]);
        let view = Extents::open(&file[..head_len(&file).unwrap()], file.len() as u64).unwrap();
        let all: Vec<Extent> = view.iter().collect();
        assert_eq!(
            all[0],
            Extent {
                name: 7,
                offset: PAGE,
                len: 100
            }
        );
        assert_eq!(all[1].offset, 2 * PAGE);
        assert_eq!(all[2].offset, 4 * PAGE);
        assert_eq!(file.len() as u64, 4 * PAGE);
        assert_eq!(view.find(0x8_0000_0000).map(|e| e.len), Some(PAGE + 1));
        assert_eq!(view.find(8), None);
        assert!(check(&file).is_ok());
    }

    #[test]
    fn names_out_of_order_are_refused_by_the_writer_and_the_reader() {
        let mut head = vec![0u8; HEADER + 2 * ROW];
        assert_eq!(
            write_head(&mut head, &[(2, 1), (2, 1)], &[0; 32]),
            Err(ExtentsError::Order)
        );
        let mut file = file_of(&[(1, b"a"), (2, b"b")]);
        file[HEADER + ROW..HEADER + ROW + 8].copy_from_slice(&1u64.to_le_bytes());
        assert_eq!(check(&file), Err(ExtentsError::Order));
    }

    #[test]
    fn a_changed_byte_anywhere_is_refused_and_never_panics() {
        let file = file_of(&[(1, &[5u8; 40]), (9, &[6u8; 3])]);
        let good = check(&file).expect("the file checks");
        for i in 0..file.len() {
            let mut bad = file.clone();
            bad[i] ^= 0x41;
            // A byte between extents is padding, outside the digest: the file's reader checks it is
            // zero (`carboy-fs`).
            if let Ok(d) = check(&bad) {
                assert_eq!(d, good, "byte {i}");
            }
        }
        // Every byte the digest covers is refused when changed.
        for i in [
            0,
            8,
            16,
            24,
            40,
            HEADER,
            HEADER + 8,
            PAGE as usize,
            PAGE as usize * 2,
        ] {
            let mut bad = file.clone();
            bad[i] ^= 0x41;
            assert!(check(&bad).is_err(), "byte {i}");
        }
    }

    #[test]
    fn a_short_or_long_file_is_refused_with_its_lengths() {
        let file = file_of(&[(1, b"abc")]);
        let head = &file[..head_len(&file).unwrap()];
        assert_eq!(
            Extents::open(head, file.len() as u64 - 1).err(),
            Some(ExtentsError::Length {
                expected: file.len() as u64,
                found: file.len() as u64 - 1
            })
        );
        assert_eq!(head_len(&file[..10]), Err(ExtentsError::Damaged));
        assert_eq!(head_len(&[0u8; 64]), Err(ExtentsError::NotExtents));
        let mut many = file.clone();
        many[16..24].copy_from_slice(&(MAX_EXTENTS + 1).to_le_bytes());
        assert_eq!(head_len(&many), Err(ExtentsError::TooMany));
        let mut version = file.clone();
        version[8] = 9;
        assert_eq!(
            Extents::open(&version[..head.len()], file.len() as u64).err(),
            Some(ExtentsError::UnsupportedVersion { found: 9 })
        );
    }

    #[test]
    fn a_length_that_overflows_is_refused() {
        let mut head = vec![0u8; HEADER + ROW];
        assert_eq!(
            write_head(&mut head, &[(1, u64::MAX - 10)], &[0; 32]),
            Err(ExtentsError::TooMany)
        );
        let mut file = file_of(&[(1, b"abc")]);
        file[HEADER + 8..HEADER + 16].copy_from_slice(&(u64::MAX - 10).to_le_bytes());
        assert_eq!(check(&file), Err(ExtentsError::TooMany));
    }
}
