//! carboy's change journal on macOS (ADR k7qa): [`FsEvents`] replays FSEvents from a stored event
//! ID and answers with the folders that changed under one root. A token is the volume's UUID and
//! an event ID, so a token from another volume, or from before the volume's journal was re-created,
//! gives a walk. Every flag that says events were merged, dropped or wrapped, or that the root
//! moved, gives a walk too. FSEvents is macOS only: elsewhere [`FsEvents::now`] fails and every
//! hint is a walk.

#![warn(missing_docs)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use poet_vm_image::journal::{
    Dirty, Hint, Journal, JournalError, Token, WalkReason, walk_is_cheaper,
};

#[cfg(target_os = "macos")]
mod mac;

/// How long a replay may take before the hint is a walk: a backstop, since a token far behind is
/// walked before it is replayed (ADR k7qa).
pub const REPLAY_LIMIT: Duration = Duration::from_secs(10);

/// What replaying one event behind a token costs, in nanoseconds, measured on an Apple M5 Pro
/// (about 38 ns an event, at 100,000,000 and 300,000,000 events behind; ADR k7qa). FSEvents'
/// event IDs count every event of the system, so the events behind a token are the current ID
/// less the token's.
pub const REPLAY_NS_PER_EVENT: u64 = 38;

/// FSEvents over the folder `root`.
pub struct FsEvents {
    root: PathBuf,
}

impl FsEvents {
    /// The folder the journal watches, as its real path.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl FsEvents {
    /// The journal of `root`. The path is resolved once, since FSEvents reports real paths.
    pub fn new(root: &Path) -> Result<FsEvents, JournalError> {
        let root = std::fs::canonicalize(root).map_err(|e| JournalError {
            detail: format!("{}: {e}", root.display()),
        })?;
        Ok(FsEvents { root })
    }
}

/// One event as FSEvents delivers it: the real path and its flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The path, as the system reports it.
    pub path: Vec<u8>,
    /// The event's flags (`kFSEventStreamEventFlag…`).
    pub flags: u32,
}

/// The flags this adapter reads.
pub mod flags {
    /// Events under the path were merged: list every folder under it.
    pub const MUST_SCAN_SUB_DIRS: u32 = 0x1;
    /// The reader fell behind and dropped events.
    pub const USER_DROPPED: u32 = 0x2;
    /// The kernel dropped events.
    pub const KERNEL_DROPPED: u32 = 0x4;
    /// The event IDs wrapped.
    pub const EVENT_IDS_WRAPPED: u32 = 0x8;
    /// The replay of history is done.
    pub const HISTORY_DONE: u32 = 0x10;
    /// The root, or a folder above it, changed.
    pub const ROOT_CHANGED: u32 = 0x20;
    /// A volume was mounted under the path.
    pub const MOUNT: u32 = 0x40;
    /// A volume was unmounted under the path.
    pub const UNMOUNT: u32 = 0x80;
}

/// Turns replayed events into a hint for `root` (a real path). The one place that reads flags.
pub fn hint_of(root: &[u8], events: &[Event]) -> Hint {
    let mut dirty: Vec<Dirty> = Vec::new();
    for e in events {
        if e.flags & (flags::USER_DROPPED | flags::KERNEL_DROPPED) != 0 {
            return Hint::Everything(WalkReason::Dropped);
        }
        if e.flags & flags::EVENT_IDS_WRAPPED != 0 {
            return Hint::Everything(WalkReason::Rewound);
        }
        if e.flags & flags::HISTORY_DONE != 0 {
            continue;
        }
        let path = e.path.strip_suffix(b"/").unwrap_or(&e.path);
        let rel = if path == root {
            Some(&[][..])
        } else {
            path.strip_prefix(root).and_then(|r| r.strip_prefix(b"/"))
        };
        if e.flags & (flags::ROOT_CHANGED | flags::MOUNT | flags::UNMOUNT) != 0 {
            // A change above the root, or a volume under it.
            if rel.is_some() || root.starts_with(path) {
                return Hint::Everything(WalkReason::RootChanged);
            }
            continue;
        }
        let Some(rel) = rel else { continue };
        dirty.push(Dirty {
            path: rel.to_vec(),
            subtree: e.flags & flags::MUST_SCAN_SUB_DIRS != 0,
        });
    }
    dirty.sort_by(|a, b| a.path.cmp(&b.path).then(b.subtree.cmp(&a.subtree)));
    dirty.dedup_by(|a, b| a.path == b.path);
    Hint::Folders(dirty)
}

const TOKEN_LEN: usize = 16 + 8;

fn token_of(uuid: [u8; 16], id: u64) -> Token {
    let mut t = uuid.to_vec();
    t.extend_from_slice(&id.to_le_bytes());
    Token(t)
}

fn parse(token: &Token) -> Option<([u8; 16], u64)> {
    if token.0.len() != TOKEN_LEN {
        return None;
    }
    let uuid = token.0[..16].try_into().ok()?;
    let id = u64::from_le_bytes(token.0[16..].try_into().ok()?);
    Some((uuid, id))
}

impl Journal for FsEvents {
    fn now(&self) -> Result<Token, JournalError> {
        #[cfg(target_os = "macos")]
        {
            let (uuid, id) = mac::now(&self.root)?;
            Ok(token_of(uuid, id))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = token_of;
            Err(JournalError {
                detail: "FSEvents is macOS only; the refresh walks".into(),
            })
        }
    }

    fn changes(&self, since: &Token, entries: u64) -> Hint {
        let Some((uuid, id)) = parse(since) else {
            return Hint::Everything(WalkReason::Rewound);
        };
        #[cfg(target_os = "macos")]
        {
            match mac::now(&self.root) {
                Ok((now_uuid, now_id)) if now_uuid == uuid => {
                    if let Some(hint) = behind(id, now_id, entries) {
                        return hint;
                    }
                }
                Ok(_) => return Hint::Everything(WalkReason::Rewound),
                Err(_) => return Hint::Everything(WalkReason::Unavailable),
            }
            match mac::replay(&self.root, id, REPLAY_LIMIT) {
                Some(events) => {
                    use std::os::unix::ffi::OsStrExt;
                    hint_of(self.root.as_os_str().as_bytes(), &events)
                }
                None => Hint::Everything(WalkReason::Unavailable),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (uuid, id, entries, behind);
            Hint::Everything(WalkReason::Unavailable)
        }
    }
}

/// The walk a token gets before any replay: [`WalkReason::Rewound`] when the token is ahead of the
/// journal, [`WalkReason::Behind`] when replaying the events since it costs more than a walk of
/// `entries`, and `None` when it is replayed.
pub fn behind(since_id: u64, now_id: u64, entries: u64) -> Option<Hint> {
    if since_id > now_id {
        return Some(Hint::Everything(WalkReason::Rewound));
    }
    walk_is_cheaper(now_id - since_id, REPLAY_NS_PER_EVENT, entries)
        .then_some(Hint::Everything(WalkReason::Behind))
}
