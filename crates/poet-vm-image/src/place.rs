//! Composing an image from parts: an image read as a [`Source`] whose files are shared, and
//! sources placed at paths over a root source (ADR k7qa). With [`crate::build::snapshot_shared`],
//! a root and the toolchains placed in it keep their bytes in their own images, and the new image
//! holds only their tables and what the other parts give.

use std::boxed::Box;
use std::vec::Vec;

use crate::build::{
    BuildError, SharedRef, Source, SourceEntry, SourceError, SourceErrorKind, SourceFile,
};
use crate::format::Kind;
use crate::image::{Entry, Image, valid_name};

/// An image read as a [`Source`]: its folders, files, symlinks and nodes as they are, with their
/// modes, times and the stat rows a refresh compares. Each file is shown as the file of the shared
/// image of index `index`, so a build given that image at that index takes it in place.
#[derive(Clone, Copy)]
pub struct ImageSource<'i, 'a> {
    image: &'i Image<'a>,
    index: u16,
}

impl<'i, 'a> ImageSource<'i, 'a> {
    /// `image`, which a build is given as its shared image of index `index`.
    pub fn new(image: &'i Image<'a>, index: u16) -> ImageSource<'i, 'a> {
        ImageSource { image, index }
    }

    fn entry(&self, path: &[u8]) -> Result<Entry<'a>, SourceError> {
        match self.image.find(path) {
            Ok(Some(e)) => Ok(e),
            Ok(None) => Err(SourceError {
                kind: SourceErrorKind::NotFound,
                detail: String::from_utf8_lossy(path).into_owned(),
            }),
            Err(e) => Err(SourceError {
                kind: SourceErrorKind::Io,
                detail: e.to_string(),
            }),
        }
    }
}

fn io(e: crate::Error) -> SourceError {
    SourceError {
        kind: SourceErrorKind::Io,
        detail: e.to_string(),
    }
}

struct Bytes<'a> {
    rest: &'a [u8],
}

impl SourceFile for Bytes<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, SourceError> {
        let n = buf.len().min(self.rest.len());
        buf[..n].copy_from_slice(&self.rest[..n]);
        self.rest = &self.rest[n..];
        Ok(n)
    }
}

impl Source for ImageSource<'_, '_> {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        let folder = self.entry(path)?;
        let mut out = Vec::with_capacity(folder.child_count() as usize);
        for c in self.image.list(&folder).map_err(io)? {
            let c = c.map_err(io)?;
            out.push(SourceEntry {
                name: c.name().to_vec(),
                kind: Some(c.kind()),
                mode: c.mode(),
                size: c.size(),
                modified: c.modified(),
                changed: c.changed(),
                inode: c.host_inode(),
            });
        }
        Ok(out)
    }

    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        let e = self.entry(path)?;
        Ok(Box::new(Bytes {
            rest: self.image.content(&e).map_err(io)?,
        }))
    }

    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        let e = self.entry(path)?;
        Ok(self.image.link_target(&e).map_err(io)?.to_vec())
    }

    fn shared(&self, path: &[u8]) -> Option<SharedRef> {
        let e = self.image.find(path).ok()??;
        (e.kind() == Kind::File).then_some(SharedRef {
            image: self.index,
            number: e.number(),
        })
    }
}

/// Sources placed at paths over a root source, as a world's root holds its toolchains and its
/// grants. A path at or under a place is answered by the place's source, the root's own entry
/// there hidden; the folders that lead to a place and that the root lacks are shown with mode
/// 0755 and no times; the deepest place that holds a path answers it. A place's own folder is
/// shown with mode 0755 and no times.
pub struct Placed<'s> {
    root: &'s dyn Source,
    places: Vec<(Vec<u8>, &'s dyn Source)>,
}

impl<'s> Placed<'s> {
    /// `root`, with nothing placed yet.
    pub fn new(root: &'s dyn Source) -> Placed<'s> {
        Placed {
            root,
            places: Vec::new(),
        }
    }

    /// Places `source` at `path`: a normalised path, not the root. A path that is not one, or a
    /// place given twice, is [`BuildError::BadName`].
    pub fn at(mut self, path: &[u8], source: &'s dyn Source) -> Result<Placed<'s>, BuildError> {
        let bad = |name: &[u8]| BuildError::BadName {
            folder: path.to_vec(),
            name: name.to_vec(),
        };
        if path.is_empty() {
            return Err(bad(b""));
        }
        if let Some(name) = path.split(|&b| b == b'/').find(|n| !valid_name(n)) {
            return Err(bad(name));
        }
        if self.places.iter().any(|(p, _)| p == path) {
            return Err(bad(path));
        }
        self.places.push((path.to_vec(), source));
        // Deepest first, so the first place that holds a path is the one that answers it.
        self.places.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
        Ok(self)
    }

    /// The source that answers `path`, and the path in its terms.
    fn route<'p>(&self, path: &'p [u8]) -> (&'s dyn Source, &'p [u8]) {
        for (place, source) in &self.places {
            if let Some(rest) = inside(path, place) {
                return (*source, rest);
            }
        }
        (self.root, path)
    }

    /// The names under `folder` that are places or lead to one.
    fn leading(&self, folder: &[u8]) -> Vec<Vec<u8>> {
        let mut names = Vec::new();
        for (place, _) in &self.places {
            let rest = if folder.is_empty() {
                Some(&place[..])
            } else {
                place
                    .strip_prefix(folder)
                    .and_then(|r| r.strip_prefix(b"/"))
            };
            if let Some(rest) = rest {
                let name = rest.split(|&b| b == b'/').next().unwrap_or(rest);
                if !names.iter().any(|n: &Vec<u8>| n == name) {
                    names.push(name.to_vec());
                }
            }
        }
        names
    }
}

/// `path` in the terms of `place`, when `path` is `place` or under it.
fn inside<'p>(path: &'p [u8], place: &[u8]) -> Option<&'p [u8]> {
    if path == place {
        return Some(b"");
    }
    path.strip_prefix(place).and_then(|r| r.strip_prefix(b"/"))
}

fn made_folder(name: Vec<u8>) -> SourceEntry {
    SourceEntry {
        name,
        kind: Some(Kind::Folder),
        mode: 0o755,
        size: 0,
        modified: (0, 0),
        changed: (0, 0),
        inode: 0,
    }
}

impl Source for Placed<'_> {
    fn list(&self, path: &[u8]) -> Result<Vec<SourceEntry>, SourceError> {
        let (source, rest) = self.route(path);
        let leading = self.leading(path);
        let mut entries = match source.list(rest) {
            Ok(entries) => entries,
            // A folder its source lacks that leads to a place is shown empty but for the way on.
            Err(e) if e.kind == SourceErrorKind::NotFound && !leading.is_empty() => Vec::new(),
            Err(e) => return Err(e),
        };
        entries.retain(|e| !leading.contains(&e.name));
        entries.extend(leading.into_iter().map(made_folder));
        Ok(entries)
    }

    fn open(&self, path: &[u8]) -> Result<Box<dyn SourceFile + '_>, SourceError> {
        let (source, rest) = self.route(path);
        source.open(rest)
    }

    fn read_link(&self, path: &[u8]) -> Result<Vec<u8>, SourceError> {
        let (source, rest) = self.route(path);
        source.read_link(rest)
    }

    fn shared(&self, path: &[u8]) -> Option<SharedRef> {
        let (source, rest) = self.route(path);
        source.shared(rest)
    }
}
