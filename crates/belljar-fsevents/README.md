# belljar-fsevents

macOS FSEvents change journal for `belljar-image`: `FsEvents`, an adapter of `belljar-image`'s `Journal` port (formerly `carboy-fsevents`, consolidated in [ADR hfk2](../../docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md)). It replays FSEvents from a stored event ID and answers with the folders that changed under one root, or a walk with its reason. It depends on `belljar-image` alone, and links CoreServices and CoreFoundation; its `unsafe` is those calls.

| Item | Does |
|---|---|
| `FsEvents::new(root)` | The journal of the folder `root`, resolved to its real path |
| `now()`, `changes(since, entries)` | The `Journal` port: a token, and the hint since one; `entries` is the walk the caller would make, and a replay costlier than it is walked |
| `hint_of(root, events)` | The one place that reads FSEvents' flags |

| FSEvents says | The hint |
|---|---|
| Events in folders under the root | those folders |
| Merged events (`MustScanSubDirs`) | that folder and everything under it |
| Dropped by the kernel or the reader | walk: `Dropped` |
| IDs wrapped, another volume UUID, a damaged token | walk: `Rewound` |
| The root moved, a volume mounted or unmounted under it | walk: `RootChanged` |
| No end of history within 10 s | walk: `Unavailable` |
| Events behind the token cost more to replay than a walk (38 ns an event against 350 ns an entry) | walk: `Behind` (ADR k7qa) |

- **A token** is the volume's journal UUID and an event ID, 24 bytes.
- **A change shows a little after it is made,** within about 100 ms on the developer's Mac, and never before its token, so it is not lost.
- **Linux and Windows:** it builds; `now()` fails with "macOS only", and every hint is a walk.
