//! A line: the images of one folder over time, in a folder of their own (ADRs 0006 and 0007).
//! Each image is named `<generation>-<digest>.img`, with a generation that grows by one at each
//! image, since a refresh that changes only times makes a new image with the same root digest.
//! The file `current` names the current image, its base when it keeps data in one, and the
//! journal token taken before the walk that made it, and the time that refresh started
//! (`checked`), one `key value` a line. A refresh writes the new image, then replaces `current`,
//! then removes every image the current one does not need, so a crash at any point leaves a
//! current image that opens. Each file is synced in order before its rename, not forced to the disk
//! (ADR k7qa): a power loss may lose the newest image, and the next refresh makes it again.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use poet_vm_image::build::{self, Previous, Refresh, Source};
use poet_vm_image::journal::{Hint, Journal, Token, WalkReason};

use crate::{
    FsError, MappedImage, finish, io_error, sync_ordered, write_atomically, write_unsynced,
};

/// The images of one folder over time, kept in the folder `dir`.
pub struct Line {
    dir: PathBuf,
    cut: Option<Cut>,
}

/// A step of a refresh after which [`Line::cut_after`] stops it, as a crash there would. For
/// crash tests.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// The new image is written under its temporary name, not synced.
    ImageWritten,
    /// The new image is synced, not renamed.
    ImageSynced,
    /// The new image has its name; `current` still names the old one.
    ImageRenamed,
    /// The new `current` is written and synced under its temporary name.
    CurrentWritten,
    /// `current` names the new image; the old images are not removed.
    CurrentRenamed,
}

/// What a refresh of a line did, and how it knew what changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refreshed {
    /// The image made, or that nothing changed.
    pub refresh: Refresh,
    /// Why every folder was listed, or `None` when a journal's hint was used.
    pub walked: Option<WalkReason>,
    /// The folders the hint left to list, when a hint was used.
    pub hinted_folders: usize,
}

const CURRENT: &str = "current";

#[derive(Default)]
struct Current {
    image: String,
    base: Option<String>,
    token: Option<Token>,
    checked: Option<(i64, u32)>,
}

fn now() -> (i64, u32) {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() as i64, d.subsec_nanos()))
        .unwrap_or((0, 0))
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn damaged_current(at: &Path) -> FsError {
    FsError::Io {
        path: at.to_path_buf(),
        kind: poet_vm_image::build::SourceErrorKind::Io,
        detail: "the line's current file names no image".into(),
    }
}

impl Line {
    /// The line kept in `dir`, which is made by the first refresh.
    pub fn new(dir: impl Into<PathBuf>) -> Line {
        Line {
            dir: dir.into(),
            cut: None,
        }
    }

    /// The same line, whose refreshes stop after `step` with an error, leaving the files as a
    /// crash there would. For crash tests.
    #[doc(hidden)]
    pub fn cut_after(self, step: Cut) -> Line {
        Line {
            cut: Some(step),
            ..self
        }
    }

    fn stop(&self, step: Cut) -> Result<(), FsError> {
        if self.cut == Some(step) {
            return Err(FsError::Io {
                path: self.dir.clone(),
                kind: poet_vm_image::build::SourceErrorKind::Io,
                detail: format!("cut after {step:?}, for a test"),
            });
        }
        Ok(())
    }

    fn read_current(&self) -> Result<Option<Current>, FsError> {
        let at = self.dir.join(CURRENT);
        let text = match fs::read_to_string(&at) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_error(&at, e)),
        };
        let mut c = Current::default();
        for line in text.lines() {
            match line.split_once(' ') {
                Some(("image", v)) => c.image = v.to_string(),
                Some(("base", v)) => c.base = Some(v.to_string()),
                // A damaged token only costs a walk.
                Some(("token", v)) => c.token = unhex(v).map(Token),
                // A damaged time only costs a read of the racy files again.
                Some(("checked", v)) => {
                    c.checked = v.split_once(' ').and_then(|(s, n)| {
                        Some((
                            s.parse().ok()?,
                            n.parse::<u32>().ok().filter(|&n| n < 1_000_000_000)?,
                        ))
                    })
                }
                _ => {}
            }
        }
        if c.image.is_empty() || c.image.contains('/') {
            return Err(damaged_current(&at));
        }
        Ok(Some(c))
    }

    fn write_current(&self, c: &Current) -> Result<(), FsError> {
        let mut text = format!("image {}\n", c.image);
        if let Some(b) = &c.base {
            text.push_str(&format!("base {b}\n"));
        }
        if let Some(t) = &c.token {
            text.push_str(&format!("token {}\n", hex(&t.0)));
        }
        if let Some((s, n)) = c.checked {
            text.push_str(&format!("checked {s} {n}\n"));
        }
        let at = self.dir.join(CURRENT);
        let tmp = self
            .dir
            .join(format!(".current.{}.partial", std::process::id()));
        // Synced through the handle that wrote it: Windows flushes only a handle opened for writing.
        fs::File::create(&tmp)
            .and_then(|mut file| {
                file.write_all(text.as_bytes())?;
                sync_ordered(&file)
            })
            .map_err(|e| io_error(&at, e))?;
        self.stop(Cut::CurrentWritten)?;
        fs::rename(&tmp, &at).map_err(|e| io_error(&at, e))
    }

    /// The file of the current image, if the line has one.
    pub fn current_path(&self) -> Result<Option<PathBuf>, FsError> {
        Ok(self.read_current()?.map(|c| self.dir.join(c.image)))
    }

    /// Whether this line retained a journal token for its next refresh.
    /// A token is only a starting point. The journal may still require a walk.
    pub fn has_token(&self) -> Result<bool, FsError> {
        Ok(self.read_current()?.is_some_and(|c| c.token.is_some()))
    }

    /// Image and optional base paths from a single read of the current pointer.
    /// Open them before the next refresh can remove either file.
    pub fn current_files(&self) -> Result<Option<(PathBuf, Option<PathBuf>)>, FsError> {
        Ok(self.read_current()?.map(|c| {
            (
                self.dir.join(c.image),
                c.base.map(|base| self.dir.join(base)),
            )
        }))
    }

    /// Maps the current image, with its base, if the line has one. Images in a line are written
    /// by carboy, so only their headers are checked; every read is still bounds-checked.
    pub fn current(&self) -> Result<Option<MappedImage>, FsError> {
        match self.read_current()? {
            None => Ok(None),
            Some(Current {
                image, base: None, ..
            }) => MappedImage::open_unchecked(&self.dir.join(image)).map(Some),
            Some(Current {
                image,
                base: Some(base),
                ..
            }) => MappedImage::open_on_unchecked(&self.dir.join(image), &self.dir.join(base))
                .map(Some),
        }
    }

    /// The next generation: one more than the largest among the line's images.
    fn next_generation(&self) -> Result<u64, FsError> {
        let mut top = 0;
        for item in fs::read_dir(&self.dir).map_err(|e| io_error(&self.dir, e))? {
            let item = item.map_err(|e| io_error(&self.dir, e))?;
            let name = item.file_name().to_string_lossy().into_owned();
            if let Some(g) = name
                .strip_suffix(".img")
                .and_then(|n| n.split_once('-'))
                .and_then(|(g, _)| g.parse::<u64>().ok())
            {
                top = top.max(g);
            }
        }
        Ok(top + 1)
    }

    /// Brings the line up to date with `source` by walking it: a snapshot when the line is empty,
    /// a refresh after that. When nothing changed, nothing is written.
    pub fn refresh(&self, source: &dyn Source) -> Result<Refresh, FsError> {
        self.refresh_with(source, build::default_threads())
    }

    /// [`Line::refresh`] on `threads` threads.
    pub fn refresh_with(&self, source: &dyn Source, threads: usize) -> Result<Refresh, FsError> {
        self.run(source, None, threads).map(|r| r.refresh)
    }

    /// Brings the line up to date with `source`, listing only the folders `journal` says changed
    /// since the token stored with the current image, and walking everything when it cannot say.
    /// The token for the next refresh is taken before anything is listed.
    pub fn refresh_from(
        &self,
        source: &dyn Source,
        journal: &dyn Journal,
    ) -> Result<Refreshed, FsError> {
        self.refresh_from_with(source, journal, build::default_threads())
    }

    /// [`Line::refresh_from`] on `threads` threads.
    pub fn refresh_from_with(
        &self,
        source: &dyn Source,
        journal: &dyn Journal,
        threads: usize,
    ) -> Result<Refreshed, FsError> {
        self.run(source, Some(journal), threads)
    }

    fn run(
        &self,
        source: &dyn Source,
        journal: Option<&dyn Journal>,
        threads: usize,
    ) -> Result<Refreshed, FsError> {
        fs::create_dir_all(&self.dir).map_err(|e| io_error(&self.dir, e))?;
        let old = self.read_current()?;
        // The token and the time are taken before anything is listed, so a change made while the
        // refresh lists is in the next refresh's hint, and a file modified then stays racy.
        let token = journal.and_then(|j| j.now().ok());
        let checked = Some(now());
        let mapped = self.current()?;
        let entries = mapped.as_ref().map_or(0, |m| u64::from(m.image().len()));
        let hint = match (journal, old.as_ref().and_then(|c| c.token.as_ref())) {
            (Some(j), Some(since)) if token.is_some() => j.changes(since, entries),
            (Some(_), _) if token.is_none() => Hint::Everything(WalkReason::Unavailable),
            _ => Hint::Everything(WalkReason::NoToken),
        };
        let (walked, hinted_folders) = match &hint {
            Hint::Everything(r) => (Some(*r), 0),
            Hint::Folders(f) => (None, f.len()),
        };
        let tmp = self
            .dir
            .join(format!(".next.{}.partial", std::process::id()));
        let made = match (&mapped, &old) {
            (Some(mapped), Some(c)) => {
                let path = self.dir.join(&c.image);
                let file_time = fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .map_err(|e| io_error(&path, e))?
                    .duration_since(UNIX_EPOCH)
                    .map(|d| (d.as_secs() as i64, d.subsec_nanos()))
                    .unwrap_or((0, 0));
                // The image was checked against the folder when it was written, and again by
                // each later refresh that found nothing changed (ADR k7qa).
                let written = c.checked.map_or(file_time, |t| t.max(file_time));
                let image = mapped.image();
                let previous = Previous {
                    image: &image,
                    written,
                };
                let (done, sink) = write_unsynced(&tmp, |sink| {
                    build::refresh_hinted(previous, &hint, source, sink, threads)
                })?;
                match done {
                    Refresh::Unchanged => {
                        // Nothing was written: the empty file goes, with no sync.
                        drop(sink);
                        let _ = fs::remove_file(&tmp);
                        // The image stays; the token and the time move on.
                        self.write_current(&Current {
                            image: c.image.clone(),
                            base: c.base.clone(),
                            token,
                            checked,
                        })?;
                        return Ok(Refreshed {
                            refresh: Refresh::Unchanged,
                            walked,
                            hinted_folders,
                        });
                    }
                    Refresh::Made(made) => {
                        self.stop(Cut::ImageWritten)?;
                        finish(sink, &tmp, &tmp)?;
                        made
                    }
                }
            }
            _ => {
                let Refresh::Made(made) = write_atomically(&tmp, &tmp, |sink| {
                    build::snapshot_with(source, sink, threads).map(Refresh::Made)
                })?
                else {
                    unreachable!("a snapshot always writes")
                };
                made
            }
        };
        self.stop(Cut::ImageSynced)?;
        // The base of the new image is the previous image, or the previous image's base.
        let base = match (made.base, &old) {
            (None, _) => None,
            (Some(d), Some(c)) => {
                let prev_has_base = mapped.as_ref().and_then(|m| m.image().base()) == Some(d);
                if prev_has_base {
                    c.base.clone()
                } else {
                    Some(c.image.clone())
                }
            }
            (Some(_), None) => unreachable!("a refresh has a previous image"),
        };
        drop(mapped);
        let name = format!("{}-{}.img", self.next_generation()?, hex(&made.digest));
        let to = self.dir.join(&name);
        fs::rename(&tmp, &to).map_err(|e| io_error(&to, e))?;
        self.stop(Cut::ImageRenamed)?;
        self.write_current(&Current {
            image: name.clone(),
            base: base.clone(),
            token,
            checked,
        })?;
        self.stop(Cut::CurrentRenamed)?;
        self.remove_unneeded(&name, base.as_deref())?;
        Ok(Refreshed {
            refresh: Refresh::Made(made),
            walked,
            hinted_folders,
        })
    }

    /// Removes every image but the current one and its base.
    fn remove_unneeded(&self, current: &str, base: Option<&str>) -> Result<(), FsError> {
        for item in fs::read_dir(&self.dir).map_err(|e| io_error(&self.dir, e))? {
            let item = item.map_err(|e| io_error(&self.dir, e))?;
            let name = item.file_name().to_string_lossy().into_owned();
            if name.ends_with(".img") && name != current && Some(name.as_str()) != base {
                fs::remove_file(item.path()).map_err(|e| io_error(&item.path(), e))?;
            }
        }
        Ok(())
    }
}
