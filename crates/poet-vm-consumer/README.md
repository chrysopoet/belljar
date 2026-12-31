# poet-vm-consumer

A consumer of poet-vm's libraries, with no code of its own. Its tests use only the public library crates (`poet-vm`, `poet-vm-hvf`, `poet-vm-image`, `poet-vm-layer`, `poet-vm-erofs`, `poet-vm-fsevents`, `poet-vm-runner`, and `poet-vm-testkit`), never the command, so a rule that only the command knows would show up as a test that cannot be written.

`tests/architecture.rs` holds the dependency rule of each crate, read from the manifests, so a forbidden dependency fails a test on every system.
