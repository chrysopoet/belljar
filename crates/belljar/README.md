# belljar (core)

What a world is, what a run returns, and the platform port that runs one. No adapter: `belljar-hvf` implements the port.

- `World`: a program, its arguments, an optional image.
- `Outcome`: status, output, exit calls, the read set summary, and the ticks the sentry spent.
- `trait Platform`: `run(&mut self, &World) -> Result<Outcome, Error>`.
- `Error`: each refusal a caller can act on, with its own variant (`ImageDamaged`, `NotStaticAarch64`, `UnknownCall`, ...).

Depends on nothing outside the workspace's `carboy` types it needs. Documented by `cargo doc`.
