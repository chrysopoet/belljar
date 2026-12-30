//! The `Journal` port (ADR k7qa): what a system's change journal says changed in a folder
//! since a token. A journal is a hint, never the truth: whatever it cannot vouch for, it answers
//! with [`Hint::Everything`] and a reason, and the refresh walks the whole folder.

/// A journal's position, opaque to carboy: the caller stores it beside the image it was taken for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token(pub Vec<u8>);

/// What changed since a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    /// Only these folders may differ: their entries are listed again, and every other folder's
    /// entries are taken from the previous image.
    Folders(Vec<Dirty>),
    /// The journal cannot say: every folder is listed.
    Everything(WalkReason),
}

/// A folder whose entries may have changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirty {
    /// The folder, a normalised path relative to the root; the root is empty.
    pub path: Vec<u8>,
    /// Whether every folder under it may have changed too, as when the journal merged its events.
    pub subtree: bool,
}

/// Why a refresh walks the whole folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkReason {
    /// There was no token: the line is new, or was made with no journal.
    NoToken,
    /// The journal dropped events, in the kernel or in the reader.
    Dropped,
    /// The token is not this journal's: the journal was re-created, the volume changed, or the
    /// token is damaged.
    Rewound,
    /// The folder itself was moved, removed or replaced, or a volume was mounted under it.
    RootChanged,
    /// The journal could not be read.
    Unavailable,
    /// The token is so far behind that replaying the journal would cost more than a walk.
    Behind,
}

/// What a walk costs for each entry of the previous image, in nanoseconds: the cheaper of the
/// walks measured for ADR k7qa (`ws-100000`; `ws-1000000` costs 1,200 ns an entry), so in doubt a
/// journal replays (ADR k7qa).
pub const WALK_NS_PER_ENTRY: u64 = 350;

/// Whether replaying `events_behind` events, at `replay_ns_per_event` each, costs more than a walk
/// of a previous image of `entries` entries. A journal that answers yes gives
/// [`Hint::Everything`] with [`WalkReason::Behind`].
pub fn walk_is_cheaper(events_behind: u64, replay_ns_per_event: u64, entries: u64) -> bool {
    events_behind.saturating_mul(replay_ns_per_event) > entries.saturating_mul(WALK_NS_PER_ENTRY)
}

/// Why a journal gave no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalError {
    /// The system's words, for a person.
    pub detail: String,
}

impl std::fmt::Display for JournalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the change journal could not be read: {}", self.detail)
    }
}

impl std::error::Error for JournalError {}

/// A change journal over one folder.
pub trait Journal: Sync {
    /// The journal's position now. Taken before a refresh walks, so a change made during the walk
    /// is in the next refresh's hint.
    fn now(&self) -> Result<Token, JournalError>;

    /// What changed since `since`, up to now. `entries` is the size of the walk the caller would
    /// make instead, the entries of its previous image: a journal whose replay would cost more
    /// answers [`Hint::Everything`] with [`WalkReason::Behind`] (see [`walk_is_cheaper`]).
    fn changes(&self, since: &Token, entries: u64) -> Hint;
}

/// Which folders a hint leaves to be listed: the dirty folders, the folders above each (whose
/// listing holds the dirty folder's own times), and every folder under a dirty subtree.
pub(crate) struct Untrusted {
    exact: std::collections::HashSet<Vec<u8>>,
    subtrees: Vec<Vec<u8>>,
}

impl Untrusted {
    pub(crate) fn of(dirty: &[Dirty]) -> Untrusted {
        let mut exact = std::collections::HashSet::new();
        let mut subtrees = Vec::new();
        for d in dirty {
            exact.insert(d.path.clone());
            let parent = match d.path.iter().rposition(|&b| b == b'/') {
                Some(i) => d.path[..i].to_vec(),
                None => Vec::new(),
            };
            exact.insert(parent);
            if d.subtree {
                subtrees.push(d.path.clone());
            }
        }
        Untrusted { exact, subtrees }
    }

    pub(crate) fn contains(&self, folder: &[u8]) -> bool {
        self.exact.contains(folder)
            || self.subtrees.iter().any(|s| {
                s.is_empty()
                    || folder == s.as_slice()
                    || (folder.starts_with(s) && folder.get(s.len()) == Some(&b'/'))
            })
    }
}
