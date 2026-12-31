//! The changeset between two images (ADR 3tun), in the form a layer gives its own ([`Change`]).
//! It reads the two images' tables and no file's bytes. Both are walked together from the root,
//! each folder's entries merged by name, and a folder whose digest is the same in both is not
//! entered: its digest covers the kind, mode, name and content of everything under it, so nothing
//! under it changed. The walk costs what changed, times the size of the folders on the way, not
//! the size of the images. Like the reader, it needs no standard library, allocates nothing, and
//! keeps no stack: it goes back up through each entry's parent.

use core::cmp::Ordering;

use crate::error::{Error, Part};
use crate::format::Kind;
use crate::image::{Entry, Image};
use crate::layer::{Change, time_of};

/// Calls `f` with each change from `before` to `after`, in the form [`crate::layer::LayerView`]
/// gives a layer's: [`Change::Removed`] for a path that was in `before` and is not in `after`, and
/// the entry as `after` holds it for a path that is new, of another kind, or whose content, mode
/// or symlink target differs. A path whose kind, mode and content are the same is not a change,
/// whatever its times. A folder is a change when it is new, of another kind, or has another mode;
/// what it holds is compared entry by entry. Each changed path is given once, the paths under a
/// removed or new folder included; the order is not part of the answer.
///
/// The two images may be of one folder over time, as the images of a line are, or of any two
/// folders. Nothing is read but their tables, and their digests are trusted, as a refresh trusts
/// them: two files are the same when their digests, modes and sizes are. Damage in either image is
/// an [`Error`], never a panic, and `f` may have been called for some changes before it.
pub fn diff<'a>(
    before: &Image<'a>,
    after: &Image<'a>,
    f: &mut dyn FnMut(&'a [u8], Change<'a>),
) -> Result<(), Error> {
    if before.digest() == after.digest() {
        return Ok(());
    }
    let mut steps = Steps::for_images(before, after);
    // The folders being merged, which have the same path in both, and the next row of each.
    let (mut bf, mut af) = (before.root()?, after.root()?);
    let (mut bi, mut be) = before.range(&bf)?;
    let (mut ai, mut ae) = after.range(&af)?;
    loop {
        steps.take()?;
        let b = if bi < be {
            Some(before.at_row(bi)?)
        } else {
            None
        };
        let a = if ai < ae {
            Some(after.at_row(ai)?)
        } else {
            None
        };
        let order = match (&b, &a) {
            (None, None) => None,
            (Some(_), None) => Some(Ordering::Less),
            (None, Some(_)) => Some(Ordering::Greater),
            (Some(b), Some(a)) => Some(b.name().cmp(a.name())),
        };
        match (order, b, a) {
            (Some(Ordering::Less), Some(b), _) => {
                bi += 1;
                f(b.path(), Change::Removed);
                each_below(before, &b, &mut steps, &mut |e| {
                    f(e.path(), Change::Removed);
                    Ok(())
                })?;
            }
            (Some(Ordering::Greater), _, Some(a)) => {
                ai += 1;
                added(after, &a, &mut steps, f)?;
            }
            (Some(Ordering::Equal), Some(b), Some(a)) => {
                bi += 1;
                ai += 1;
                if b.kind() != a.kind() {
                    each_below(before, &b, &mut steps, &mut |e| {
                        f(e.path(), Change::Removed);
                        Ok(())
                    })?;
                    added(after, &a, &mut steps, f)?;
                    continue;
                }
                let changed = match a.kind() {
                    Kind::File => {
                        b.mode() != a.mode() || b.size() != a.size() || b.digest() != a.digest()
                    }
                    Kind::Symlink => b.digest() != a.digest(),
                    Kind::Folder | Kind::Fifo | Kind::Socket => b.mode() != a.mode(),
                };
                if changed {
                    f(a.path(), change_of(after, &a)?);
                }
                if a.kind() == Kind::Folder && b.digest() != a.digest() {
                    (bf, af) = (b, a);
                    (bi, be) = before.range(&bf)?;
                    (ai, ae) = after.range(&af)?;
                }
            }
            _ => {
                // Both folders are done: go back up to the folders that hold them.
                match (bf.row(), af.row()) {
                    (0, 0) => return Ok(()),
                    (0, _) | (_, 0) => return Err(damaged()),
                    _ => {}
                }
                let (bc, ac) = (bf, af);
                bf = before.parent(&bc)?;
                af = after.parent(&ac)?;
                (bi, be) = before.range(&bf)?;
                (ai, ae) = after.range(&af)?;
                if !(bi..be).contains(&bc.row()) || !(ai..ae).contains(&ac.row()) {
                    return Err(damaged());
                }
                bi = bc.row() + 1;
                ai = ac.row() + 1;
            }
        }
    }
}

fn damaged() -> Error {
    Error::Damaged {
        part: Part::Entries,
    }
}

/// A bound on the walk's steps. On images that are whole it is never reached: each entry is
/// visited at most once, and each folder is left once. Damaged parents or ranges that would send
/// the walk round for ever are stopped by it.
struct Steps(u64);

impl Steps {
    fn for_images(before: &Image<'_>, after: &Image<'_>) -> Steps {
        Steps(2 * (u64::from(before.len()) + u64::from(after.len())) + 4)
    }

    fn take(&mut self) -> Result<(), Error> {
        self.0 = self.0.checked_sub(1).ok_or_else(damaged)?;
        Ok(())
    }
}

/// Gives the new entry `a` of `after`, and everything under it, as changes.
fn added<'a>(
    after: &Image<'a>,
    a: &Entry<'a>,
    steps: &mut Steps,
    f: &mut dyn FnMut(&'a [u8], Change<'a>),
) -> Result<(), Error> {
    f(a.path(), change_of(after, a)?);
    each_below(after, a, steps, &mut |e| {
        f(e.path(), change_of(after, e)?);
        Ok(())
    })
}

/// Visits every entry under `top`; nothing when `top` is not a folder.
fn each_below<'a>(
    image: &Image<'a>,
    top: &Entry<'a>,
    steps: &mut Steps,
    visit: &mut dyn FnMut(&Entry<'a>) -> Result<(), Error>,
) -> Result<(), Error> {
    if top.kind() != Kind::Folder {
        return Ok(());
    }
    let mut folder = *top;
    let (mut i, mut end) = image.range(&folder)?;
    loop {
        steps.take()?;
        if i < end {
            let e = image.at_row(i)?;
            i += 1;
            visit(&e)?;
            if e.kind() == Kind::Folder {
                folder = e;
                (i, end) = image.range(&folder)?;
            }
        } else {
            if folder.row() == top.row() {
                return Ok(());
            }
            let child = folder;
            folder = image.parent(&child)?;
            (i, end) = image.range(&folder)?;
            if folder.row() < top.row() || !(i..end).contains(&child.row()) {
                return Err(damaged());
            }
            i = child.row() + 1;
        }
    }
}

/// The entry `a` of `after`, as a change.
fn change_of<'a>(after: &Image<'a>, a: &Entry<'a>) -> Result<Change<'a>, Error> {
    let modified = time_of(a);
    Ok(match a.kind() {
        Kind::Folder => Change::Folder {
            mode: a.mode(),
            modified,
        },
        Kind::File => Change::File {
            mode: a.mode(),
            size: a.size(),
            modified,
        },
        Kind::Symlink => Change::Symlink {
            target: after.link_target(a)?,
            modified,
        },
        kind @ (Kind::Fifo | Kind::Socket) => Change::Node {
            kind,
            mode: a.mode(),
            modified,
        },
    })
}
