//! Host evidence for immutable images (ADR 3tun). Paths are image-relative.

use std::collections::BTreeSet;

use crate::{Entry, Error, Image, Kind, ReadSet, diff, miss_hash};

/// A changed path with image-local entry numbers and content digests.
pub struct Object<'a> {
    /// Path within the snapshot.
    pub path: &'a [u8],
    /// Previous entry, absent on creation.
    pub before: Option<Entry<'a>>,
    /// Current entry, absent on removal.
    pub after: Option<Entry<'a>>,
}

/// Changes to direct, canonical lookups. A rename is a removal and an addition.
pub struct Observations<'a> {
    /// Changed entries as reported by the image diff.
    pub objects: Vec<Object<'a>>,
    /// Changed name and kind listings, including created and removed directories.
    pub listings: BTreeSet<&'a [u8]>,
    /// Previously absent paths now present.
    pub satisfied: BTreeSet<&'a [u8]>,
}

/// Content changes between two trusted snapshots, including both ends of a rename.
pub struct Delta<'a> {
    before: [u8; 32],
    after: [u8; 32],
    paths: Vec<&'a [u8]>,
}

impl<'a> Delta<'a> {
    /// Return no evidence when refresh coverage is uncertain. Discard partial diffs.
    pub fn between(
        before: &Image<'a>,
        after: &Image<'a>,
        covered: bool,
    ) -> Result<Option<Self>, Error> {
        if !covered {
            return Ok(None);
        }
        let mut paths = Vec::new();
        diff(before, after, &mut |path, _| paths.push(path))?;
        Ok(Some(Self {
            before: before.digest(),
            after: after.digest(),
            paths,
        }))
    }

    /// The revision to attach to validated evidence.
    pub fn revision(&self) -> [u8; 32] {
        self.after
    }

    /// Added, removed or modified paths in unspecified order.
    pub fn paths(&self) -> &[&'a [u8]] {
        &self.paths
    }

    /// Return affected call IDs in input order. Use the exact original image
    /// (entry numbers are local to it) and quiescent read sets from that image.
    /// An incomplete set or wrong revision makes the entire result unknown.
    /// Folder accesses cover their subtree. A miss hash collision can only
    /// force an extra read. Like the diff, this excludes timestamps.
    pub fn stale_calls(
        &self,
        original: &Image<'_>,
        calls: &[(u64, &ReadSet<'_>)],
    ) -> Result<Option<Vec<u64>>, Error> {
        if original.digest() != self.before || calls.iter().any(|(_, set)| set.is_incomplete()) {
            return Ok(None);
        }
        let changed: BTreeSet<_> = self.paths.iter().map(|path| miss_hash(&[path])).collect();
        let mut stale = Vec::new();
        for &(id, set) in calls {
            let mut affected = set.misses().any(|hash| changed.contains(&hash));
            for number in set.numbers() {
                let entry = original.entry(number)?;
                affected |= !self.reusable(self.before, Some(&[entry.path()]));
            }
            if affected {
                stale.push(id);
            }
        }
        Ok(Some(stale))
    }

    /// Resolve changed paths in their respective images. Refresh on a mismatched
    /// revision or an error. Recheck symlink dependencies separately.
    pub fn observations(
        &self,
        before: &Image<'a>,
        after: &Image<'a>,
    ) -> Result<Option<Observations<'a>>, Error> {
        if before.digest() != self.before || after.digest() != self.after {
            return Ok(None);
        }
        let mut objects = Vec::new();
        let mut listings = BTreeSet::new();
        let mut satisfied = BTreeSet::new();
        for &path in &self.paths {
            let old = before.find(path)?;
            let new = after.find(path)?;
            if old.is_none() {
                if new.is_none() {
                    return Ok(None);
                }
                satisfied.insert(path);
            }
            let from = old.as_ref().map(Entry::kind);
            let to = new.as_ref().map(Entry::kind);
            if from != to {
                let end = path.iter().rposition(|&b| b == b'/').unwrap_or(0);
                listings.insert(&path[..end]);
                if from == Some(Kind::Folder) || to == Some(Kind::Folder) {
                    listings.insert(path);
                }
            }
            objects.push(Object {
                path,
                before: old,
                after: new,
            });
        }
        Ok(Some(Observations {
            objects,
            listings,
            satisfied,
        }))
    }

    /// Require a complete list of canonical paths, including searched subtrees.
    /// Use None for uncertain dependencies. An empty path denotes the whole tree.
    pub fn reusable(&self, revision: [u8; 32], dependencies: Option<&[&[u8]]>) -> bool {
        revision == self.before
            && dependencies.is_some_and(|paths| {
                paths.iter().all(|path| {
                    (path.is_empty() || path.split(|&b| b == b'/').all(crate::valid_name))
                        && !self
                            .paths
                            .iter()
                            .any(|change| contains(path, change) || contains(change, path))
                })
            })
    }
}

fn contains(parent: &[u8], path: &[u8]) -> bool {
    parent.is_empty()
        || path == parent
        || path
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with(b"/"))
}
