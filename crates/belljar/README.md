# belljar (core)

What a world is, what a run returns, and the platform port that runs one. No adapter: `belljar-hvf` implements the port.

- `World`: a program, its arguments, an optional image, an optional layer path where its writes are kept, and an optional `Cancel` (`cancelled_by`).
- `Cancel`: a handle that ends a run from outside it, on Ctrl-C or at a caller's time limit. `cancel()`, `is_cancelled()`, and `watch(f)` for a platform, which calls `f` on a cancel (at once if it was made) until the `Watch` is dropped. A cancelled run is `Error::Cancelled` and leaves no layer file ([ADR 0052](../../docs/adr/2026-12-11-111447-8h9x-a-run-can-be-cancelled-ctrl-c-is-exit-130-and-leaves-no-layer.md)).
- `Outcome`: status, output, exit calls, the read set summary, the ticks the sentry spent, and the spills of its layer (`spills`, `spilled_bytes`).
- `trait Platform`: `run(&mut self, &World) -> Result<Outcome, Error>`.
- `Error`: each refusal a caller can act on, with its own variant (`ImageDamaged`, `NotAarch64Program`, `InterpreterNotFound`, `UnknownCall`, `Cancelled`, ...).

Depends on nothing outside the workspace's `carboy` types it needs. Documented by `cargo doc`.
