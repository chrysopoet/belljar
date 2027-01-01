//! Stack-allocated normalised paths and symlink-following resolution over a layer or image.

use poet_vm_image::Kind;
use poet_vm_image::layer::{LayerError, LayerView, Stat};

use crate::{PATH_MAX, errno};

use super::layer_errno;

/// Symlinks followed in one resolution before it gives `ELOOP`, as on Linux.
const MAX_LINKS: u32 = 40;
/// The longest name in a path, as on Linux.
const NAME_MAX: usize = 255;

/// A path on the sentry's stack: relative to the world's root, normalised, with no leading `/`.
/// The root is the empty path. It is 4 KiB, so it is filled where its owner keeps it and never
/// moved: every function that makes a path takes `&mut PathBuf`.
pub(crate) struct PathBuf {
    /// Only the first `n` bytes are written; the rest is never read, so it is not cleared.
    b: core::mem::MaybeUninit<[u8; PATH_MAX]>,
    pub(crate) n: usize,
}

impl PathBuf {
    #[inline(always)]
    pub(crate) fn root() -> PathBuf {
        PathBuf {
            b: core::mem::MaybeUninit::uninit(),
            n: 0,
        }
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the buffer is PATH_MAX bytes; only `[..n]` is read, and it was written first.
        // `u8` has no invalid values, and nothing reads past `n`.
        unsafe { core::slice::from_raw_parts_mut(self.b.as_mut_ptr().cast::<u8>(), PATH_MAX) }
    }

    /// Makes the path the root.
    pub(crate) fn clear(&mut self) {
        self.n = 0;
    }

    /// Makes the path a copy of `bytes`, as given: not normalised.
    pub(crate) fn set(&mut self, bytes: &[u8]) -> Result<(), i64> {
        self.n = 0;
        self.append(bytes)
    }

    /// Replaces the bytes before `pos` with `head`: what follows `pos` moves to after `head`.
    fn splice(&mut self, pos: usize, head: &[u8]) -> Result<(), i64> {
        let tail = self.n - pos;
        let end = head.len() + tail;
        if end >= PATH_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        let b = self.bytes_mut();
        b.copy_within(pos..pos + tail, head.len());
        b[..head.len()].copy_from_slice(head);
        self.n = end;
        Ok(())
    }

    pub(crate) fn as_bytes(&self) -> &[u8] {
        // SAFETY: the first `n` bytes were written by `append`.
        unsafe { core::slice::from_raw_parts(self.b.as_ptr().cast::<u8>(), self.n) }
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(), i64> {
        let end = self.n + bytes.len();
        if end >= PATH_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        let n = self.n;
        self.bytes_mut()[n..end].copy_from_slice(bytes);
        self.n = end;
        Ok(())
    }

    /// Adds a name at the end.
    pub(crate) fn push(&mut self, name: &[u8]) -> Result<(), i64> {
        if self.n > 0 {
            self.append(b"/")?;
        }
        self.append(name)
    }

    /// Takes the last name off; the root stays the root.
    pub(crate) fn pop(&mut self) {
        self.n = self
            .as_bytes()
            .iter()
            .rposition(|&c| c == b'/')
            .unwrap_or(0);
    }
}

/// What a resolution found; its path is in the buffer the caller gave.
pub(crate) struct Found {
    /// What the path is, or `None` when only its last name is missing: its folder exists.
    pub(crate) stat: Option<Stat>,
    /// Whether the path the program gave ended with `/`.
    pub(crate) trailing: bool,
}

/// A tree a path is resolved in: a layer over its image, or the image alone.
pub(crate) trait Tree {
    /// What `path` is.
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError>;
    /// The target of the symlink at `path`.
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError>;
}

impl Tree for LayerView<'_, '_, '_> {
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        LayerView::stat(self, path)
    }
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError> {
        LayerView::read_link(self, path)
    }
}

/// The image alone, as a tree: a sealed world's paths.
pub(crate) struct ImageTree<'i, 'a>(pub(crate) &'i poet_vm_image::Image<'a>);

impl ImageTree<'_, '_> {
    fn entry(&self, path: &[u8]) -> Result<poet_vm_image::Entry<'_>, LayerError> {
        let found = if path.is_empty() {
            self.0.root().map(Some)
        } else {
            self.0.find(path)
        };
        found
            .map_err(|_| LayerError::Damaged)?
            .ok_or(LayerError::NotFound)
    }
}

impl Tree for ImageTree<'_, '_> {
    fn stat(&self, path: &[u8]) -> Result<Stat, LayerError> {
        let e = self.entry(path)?;
        Ok(Stat {
            kind: e.kind(),
            mode: e.mode(),
            size: if e.kind() == Kind::Folder {
                0
            } else {
                e.size()
            },
            number: e.number(),
            modified: poet_vm_image::layer::time_of(&e),
        })
    }
    fn read_link(&self, path: &[u8]) -> Result<&[u8], LayerError> {
        let e = self.entry(path)?;
        if e.kind() != Kind::Symlink {
            return Err(LayerError::NotASymlink);
        }
        self.0.link_target(&e).map_err(|_| LayerError::Damaged)
    }
}

/// Resolves `raw` in `tree` from the folder `out` holds, and leaves the path found in `out`: `.`
/// and `..` are taken by name, `..` at the root stays at the root, and a symlink is followed, its
/// absolute target from the world's root, at most `MAX_LINKS` times. A symlink in the last name is
/// followed only when `follow` says so, or when the path ends with `/`. Each entry found is passed
/// to `stat`, each path not found to `miss`.
pub(crate) fn resolve_path(
    tree: &dyn Tree,
    raw: &[u8],
    follow: bool,
    out: &mut PathBuf,
    stat: &dyn Fn(&Stat),
    miss: &dyn Fn(&[u8]),
) -> Result<Found, i64> {
    if raw.first() == Some(&b'/') {
        out.clear();
    }
    let mut rest = PathBuf::root();
    rest.set(raw)?;
    let mut pos = 0usize;
    let mut links = 0u32;
    loop {
        let r = rest.as_bytes();
        while pos < r.len() && r[pos] == b'/' {
            pos += 1;
        }
        if pos == r.len() {
            // Nothing more: the path named a folder, with `/` at its end, or was `/` itself.
            let st = tree.stat(out.as_bytes()).map_err(layer_errno)?;
            if st.kind != Kind::Folder {
                return Err(errno::ENOTDIR);
            }
            stat(&st);
            return Ok(Found {
                stat: Some(st),
                trailing: true,
            });
        }
        let end = r[pos..]
            .iter()
            .position(|&c| c == b'/')
            .map_or(r.len(), |i| pos + i);
        let last = r[end..].iter().all(|&c| c == b'/');
        let trailing = last && end < r.len();
        let start = pos;
        pos = end;
        let comp = &r[start..end];
        if comp == b"." || comp == b".." {
            if comp == b".." {
                out.pop();
            }
            if last {
                let st = tree.stat(out.as_bytes()).map_err(layer_errno)?;
                stat(&st);
                return Ok(Found {
                    stat: Some(st),
                    trailing,
                });
            }
            continue;
        }
        if comp.len() > NAME_MAX {
            return Err(errno::ENAMETOOLONG);
        }
        out.push(comp)?;
        let st = match tree.stat(out.as_bytes()) {
            Ok(st) => st,
            Err(LayerError::NotFound) => {
                miss(out.as_bytes());
                if last {
                    return Ok(Found {
                        stat: None,
                        trailing,
                    });
                }
                return Err(errno::ENOENT);
            }
            Err(LayerError::BadName) => return Err(errno::EINVAL),
            Err(e) => return Err(layer_errno(e)),
        };
        if st.kind == Kind::Symlink && (!last || follow || trailing) {
            links += 1;
            if links > MAX_LINKS {
                return Err(errno::ELOOP);
            }
            let target = tree.read_link(out.as_bytes()).map_err(layer_errno)?;
            if target.is_empty() {
                return Err(errno::ENOENT);
            }
            out.pop();
            if target[0] == b'/' {
                // The world's root is the image's: an absolute target starts there.
                out.clear();
            }
            // What follows the link, from its `/`: nothing when the link was the last name, so a
            // file target stays a file.
            rest.splice(pos, target)?;
            pos = 0;
            continue;
        }
        if !last && st.kind != Kind::Folder {
            return Err(errno::ENOTDIR);
        }
        if last {
            if trailing && st.kind != Kind::Folder {
                return Err(errno::ENOTDIR);
            }
            stat(&st);
            return Ok(Found {
                stat: Some(st),
                trailing,
            });
        }
    }
}

/// The path of the image's entry `number`, from the root, into `out`.
pub(crate) fn image_path(
    image: &poet_vm_image::Image<'_>,
    number: poet_vm_image::Number,
    out: &mut PathBuf,
) -> Result<(), i64> {
    let e = image.entry(number).map_err(|_| errno::EIO)?;
    out.set(e.path())
}
