# belljar-consumer

A consumer of belljar's libraries, with no code of its own. Its tests use only `belljar`, `belljar-hvf` and `belljar-testkit`, never the command, so a rule that only the command knows would show up as a test that cannot be written.

`tests/architecture.rs` holds the dependency rule of each crate, read from the manifests, so a forbidden dependency fails a test on every system.
