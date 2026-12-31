//! Resolving a path within one image (ADR k7qa): `.`, `..` and symlinks are followed
//! inside the image, with a limit on links, and what stops a resolution is an answer, not a guess.
//! Nothing is allocated: the work left is a fixed stack of borrowed slices.

use crate::error::Error;
use crate::format::{Kind, MAX_LINKS};
use crate::image::{Entry, Image, Number};
use crate::readset::{Access, ReadSet};

/// Whether a symlink in the last component is followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Last {
    /// Follow it, as `open` and `stat` do.
    Follow,
    /// Give the symlink itself, as `lstat` and `readlink` do.
    NoFollow,
}

/// What stopped a resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop<'a> {
    /// A component is not in its folder. `folder` is the folder it was looked for in.
    NotFound {
        /// The folder searched.
        folder: Number,
    },
    /// A component other than the last is not a folder.
    NotAFolder {
        /// The entry that is not a folder.
        entry: Number,
    },
    /// More than 40 symlinks were followed.
    Loop,
    /// A symlink's target is absolute, so it leaves the image; where it leads is the caller's.
    Leaves {
        /// The symlink.
        link: Number,
        /// Its target, borrowed from the image.
        target: &'a [u8],
    },
    /// `..` was taken from the image's root.
    AboveRoot,
    /// The image is damaged.
    Damaged(Error),
}

impl From<Error> for Stop<'_> {
    fn from(e: Error) -> Self {
        Stop::Damaged(e)
    }
}

const DEPTH: usize = MAX_LINKS as usize + 1;

/// Resolves `path` from the folder `from` (a path starting with `/` from the image's root), and
/// records each entry found, and each name not found, in `reads` if given.
///
/// The path may be borrowed for less time than the image: the entry found is the image's. A path
/// of one name, the most common lookup (a file opened in its folder), is answered with one search
/// of the folder (ADR w5ne).
pub fn resolve<'a, 'p>(
    image: &Image<'a>,
    from: Number,
    path: &'p [u8],
    last: Last,
    reads: Option<&ReadSet<'_>>,
) -> Result<Entry<'a>, Stop<'a>>
where
    'a: 'p,
{
    let first = path.first().copied();
    let cur = if first == Some(b'/') {
        image.root()?
    } else {
        image.entry(from)?
    };
    if first.is_some_and(|b| b != b'/' && b != b'.')
        && !path.contains(&b'/')
        && let Some(found) = one_name(image, &cur, path, reads)?
    {
        return Ok(found);
    }
    // A symlink: the general path below follows it, or gives it, as `last` says.
    resolve_parts(image, cur, path, last, reads)
}

/// A path of one plain name in `folder`: the entry, unless it is a symlink, which the general path
/// resolves. A name that is not there is recorded as a miss, as the general path does.
#[inline]
fn one_name<'a>(
    image: &Image<'a>,
    folder: &Entry<'a>,
    name: &[u8],
    reads: Option<&ReadSet<'_>>,
) -> Result<Option<Entry<'a>>, Stop<'a>> {
    if folder.kind() != Kind::Folder {
        return Err(Stop::NotAFolder {
            entry: folder.number(),
        });
    }
    match image.find_child(folder, name)? {
        Some(child) if child.kind() == Kind::Symlink => Ok(None),
        Some(child) => {
            if let Some(reads) = reads {
                reads.record(Access::Lookup, child.number());
            }
            Ok(Some(child))
        }
        None => {
            if let Some(reads) = reads {
                if folder.path().is_empty() {
                    reads.record_miss(&[name]);
                } else {
                    reads.record_miss(&[folder.path(), b"/", name]);
                }
            }
            Err(Stop::NotFound {
                folder: folder.number(),
            })
        }
    }
}

/// The general resolution: `.`, `..`, several names and symlinks.
fn resolve_parts<'a, 'p>(
    image: &Image<'a>,
    mut cur: Entry<'a>,
    path: &'p [u8],
    last: Last,
    reads: Option<&ReadSet<'_>>,
) -> Result<Entry<'a>, Stop<'a>>
where
    'a: 'p,
{
    let mut stack: [&'p [u8]; DEPTH] = [&[]; DEPTH];
    stack[0] = path;
    let mut depth = 1usize;
    let mut links = 0u32;
    loop {
        // The next component, from the top of the stack.
        let name = loop {
            if depth == 0 {
                return Ok(cur);
            }
            let top = &mut stack[depth - 1];
            let trimmed = trim_slashes(top);
            if trimmed.is_empty() {
                depth -= 1;
                continue;
            }
            let end = trimmed
                .iter()
                .position(|&b| b == b'/')
                .unwrap_or(trimmed.len());
            let (name, rest) = trimmed.split_at(end);
            *top = rest;
            break name;
        };
        let is_last = stack[..depth].iter().all(|s| trim_slashes(s).is_empty());
        if cur.kind() != Kind::Folder {
            return Err(Stop::NotAFolder {
                entry: cur.number(),
            });
        }
        if name == b"." {
            continue;
        }
        if name == b".." {
            if cur.path().is_empty() {
                return Err(Stop::AboveRoot);
            }
            cur = image.parent(&cur)?;
            continue;
        }
        let child = match image.find_child(&cur, name)? {
            Some(child) => child,
            None => {
                if let Some(reads) = reads {
                    if cur.path().is_empty() {
                        reads.record_miss(&[name]);
                    } else {
                        reads.record_miss(&[cur.path(), b"/", name]);
                    }
                }
                return Err(Stop::NotFound {
                    folder: cur.number(),
                });
            }
        };
        if let Some(reads) = reads {
            reads.record(Access::Lookup, child.number());
        }
        if child.kind() == Kind::Symlink && !(is_last && last == Last::NoFollow) {
            links += 1;
            if links > MAX_LINKS || depth == DEPTH {
                return Err(Stop::Loop);
            }
            let target = image.link_target(&child)?;
            if target.first() == Some(&b'/') {
                return Err(Stop::Leaves {
                    link: child.number(),
                    target,
                });
            }
            stack[depth] = target;
            depth += 1;
            // `cur` stays the folder that holds the link.
            continue;
        }
        cur = child;
    }
}

fn trim_slashes(s: &[u8]) -> &[u8] {
    let start = s.iter().position(|&b| b != b'/').unwrap_or(s.len());
    &s[start..]
}
