//! Paths of a world that take no write (ADR rncn), as a folder mounted read-only takes none: a
//! change at or under one is `EROFS`, while the rest of the layer takes changes.
//!
//! The caller gives the list before the run, in the sentry's own memory, which the program cannot
//! reach. Each path is absolute and written once, normalised, and ended by a zero byte; an empty
//! entry ends the list.
//!
//! ```
//! use belljar_linux::read_only::{covers, encode};
//! let mut list = [0u8; 64];
//! encode([&b"/vendor/"[..], b"/etc//ssl"], &mut list).unwrap();
//! assert!(covers(&list, b"vendor/made.txt"));
//! assert!(covers(&list, b"etc/ssl"));
//! assert!(!covers(&list, b"vendors"));
//! assert!(!covers(&list, b"etc"));
//! ```

/// The bytes the list takes at most, its end among them.
pub const MAX: usize = 2048;

/// Disjoint from a normal prefix list, which starts with slash or NUL.
/// A sealed static reader receives this tag, one absolute path and a NUL.
pub const SINGLE_READ: u8 = 0xff;

/// Why a list was refused. Each is a constant identity: a caller matches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A path does not start with `/`, or holds `.` or `..`.
    NotAbsolute,
    /// The paths do not fit [`MAX`] bytes.
    TooLong,
}

/// Writes `paths` into `out` as the list [`covers`] reads, each made normal (repeated and final
/// slashes dropped), and gives the bytes it used.
pub fn encode<'p>(
    paths: impl IntoIterator<Item = &'p [u8]>,
    out: &mut [u8],
) -> Result<usize, Refused> {
    let len = out.len().min(MAX);
    let out = &mut out[..len];
    let mut at = 0;
    let mut put = |b: u8, at: &mut usize| -> Result<(), Refused> {
        *out.get_mut(*at).ok_or(Refused::TooLong)? = b;
        *at += 1;
        Ok(())
    };
    for path in paths {
        if path.first() != Some(&b'/') {
            return Err(Refused::NotAbsolute);
        }
        put(b'/', &mut at)?;
        let mut first = true;
        for part in path.split(|&b| b == b'/').filter(|p| !p.is_empty()) {
            if part == b"." || part == b".." {
                return Err(Refused::NotAbsolute);
            }
            if !first {
                put(b'/', &mut at)?;
            }
            first = false;
            for &b in part {
                put(b, &mut at)?;
            }
        }
        put(0, &mut at)?;
    }
    put(0, &mut at)?;
    Ok(at)
}

/// Whether `path`, a path of the layer (from the root, without its first slash), is at or under
/// a path of `list`. A list without its end is read as far as it goes.
pub fn covers(list: &[u8], path: &[u8]) -> bool {
    let mut rest = list;
    while let Some(end) = rest.iter().position(|&b| b == 0) {
        let entry = &rest[..end];
        if entry.is_empty() {
            return false;
        }
        let entry = &entry[1..];
        if entry.is_empty()
            || path == entry
            || (path.starts_with(entry) && path.get(entry.len()) == Some(&b'/'))
        {
            return true;
        }
        rest = &rest[end + 1..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(paths: &[&[u8]]) -> [u8; MAX] {
        let mut out = [0u8; MAX];
        encode(paths.iter().copied(), &mut out).unwrap();
        out
    }

    #[test]
    fn a_path_covers_itself_and_what_is_under_it_and_nothing_beside_it() {
        let l = list(&[b"/vendor", b"/opt/disk/"]);
        assert!(covers(&l, b"vendor"));
        assert!(covers(&l, b"vendor/a/b"));
        assert!(covers(&l, b"opt/disk/x"));
        assert!(!covers(&l, b"vendored"));
        assert!(!covers(&l, b"opt"));
        assert!(!covers(&l, b""), "the root is not under a path");
    }

    #[test]
    fn the_root_covers_every_path_and_an_empty_list_none() {
        let root = list(&[b"//"]);
        assert!(covers(&root, b""));
        assert!(covers(&root, b"any/thing"));
        let none = list(&[]);
        assert!(!covers(&none, b"any"));
        assert!(!covers(&[], b"any"), "an empty area covers nothing");
    }

    #[test]
    fn a_relative_path_or_one_with_dots_is_refused() {
        let mut out = [0u8; MAX];
        assert_eq!(
            encode([&b"vendor"[..]], &mut out),
            Err(Refused::NotAbsolute)
        );
        assert_eq!(
            encode([&b"/a/../b"[..]], &mut out),
            Err(Refused::NotAbsolute)
        );
        assert_eq!(
            encode([&b"/a/./b"[..]], &mut out),
            Err(Refused::NotAbsolute)
        );
        assert_eq!(encode([&b""[..]], &mut out), Err(Refused::NotAbsolute));
    }

    #[test]
    fn paths_beyond_the_area_are_refused() {
        let long = [b'a'; MAX];
        let mut path = vec![b'/'];
        path.extend_from_slice(&long[..MAX - 3]);
        let mut out = [0u8; MAX];
        assert_eq!(
            encode([&path[..]], &mut out),
            Ok(MAX),
            "slash, name, end and list's end fit"
        );
        path.push(b'a');
        assert_eq!(encode([&path[..]], &mut out), Err(Refused::TooLong));
        let mut big = vec![0u8; MAX * 2];
        assert_eq!(
            encode([&path[..]], &mut big),
            Err(Refused::TooLong),
            "the area is MAX"
        );
    }
}
