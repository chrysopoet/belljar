# belljar (core)

What a world is, what a run returns, and the platform port that runs one. No adapter: `belljar-hvf` implements the port.

- `World`: a program, its arguments, an optional image, an optional layer path where its writes are kept, an optional `Cancel` (`cancelled_by`), the bytes of its standard input (`input`, then end of file), whether it is deterministic, with a seed (`deterministic(seed)`: the same world gives the same output every time; [ADR h5d2](../../docs/adr/2026-12-14-215112-h5d2-a-deterministic-mode-one-thread-at-a-time-in-a-fixed-order-a.md)), and, for a clone, the snapshot it starts from (`World::clone_of(path)`; [ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)).
- `Cancel`: a handle that ends a run from outside it, on Ctrl-C or at a caller's time limit. `cancel()`, `is_cancelled()`, and `watch(f)` for a platform, which calls `f` on a cancel (at once if it was made) until the `Watch` is dropped. A cancelled run is `Error::Cancelled` and leaves no layer file ([ADR qsu9](../../docs/adr/2026-12-11-104134-qsu9-command-line.md)).
- `Outcome`: status, output, exit calls, the read set summary, the ticks the sentry spent, and the spills of its layer (`spills`, `spilled_bytes`).
- `trait Platform`: `run(&mut self, &World) -> Result<Outcome, Error>`, and `snapshot(&mut self, &World, &Path) -> Result<Snapshot, Error>`, which runs a world until its program reads standard input with none left and keeps it in a file that clones start from ([ADR pn7j](../../docs/adr/2026-12-14-213252-pn7j-clones-of-a-running-world-a-world-kept-at-its-read-of-standa.md)).
- `Snapshot`: the file's path, its digest, the memory it keeps in bytes, and the output before the wait.
- `Error`: each refusal a caller can act on, with its own variant (`ImageDamaged`, `NotAarch64Program`, `InterpreterNotFound`, `UnknownCall`, `Cancelled`, `NotPaused`, `SnapshotRefused`, `SnapshotMismatch`, ...).

Depends on nothing outside the workspace's `carboy` types it needs. Documented by `cargo doc`.
