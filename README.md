# belljar

Process VM. Runs an untrusted Linux program in a hardware-isolated process with no guest kernel, on macOS, Linux and Windows: a small sentry of its own answers the program's system calls, and a running world can be cloned.

Part of the [chrysopoet](https://github.com/chrysopoet) family. Stage: incubating. macOS (Apple silicon, Hypervisor.framework) is the verified system; Linux and Windows are not verified in behaviour.

## Golden path

Needs a static aarch64 Linux program and a carboy image (carboy is the image format product; its crate is named in the core):

```sh
cargo run -p belljar-cli -- run --image tree.img -- ./read_tree
```

The run prints the program's standard output and exits with its status. A test runs this command as written (`the_golden_path_of_the_readme_runs`). `--json` prints the run's output, read set and ticks; `belljar schema` describes both.

## Parts

- [`belljar`](crates/belljar/README.md): the core: the world, the outcome, the platform port and its errors.
- [`belljar-linux`](crates/belljar-linux/README.md): the sentry's answers to the file calls, `no_std`, for the guest.
- [`belljar-sentry`](crates/belljar-sentry/README.md): the guest program that runs `belljar-linux` at EL1, built for `aarch64-unknown-none-softfloat`.
- [`belljar-hvf`](crates/belljar-hvf/README.md): the macOS platform on Hypervisor.framework.
- [`belljar-cli`](crates/belljar-cli/README.md): the `belljar` command.
- [`belljar-testkit`](crates/belljar-testkit/README.md): test programs and a scripted platform.
- [`belljar-consumer`](crates/belljar-consumer/README.md): tests that use only the libraries, as another product would.

## Decisions

The design is recorded in [`docs/adr/`](docs/adr/). Start with [ADR 0001](docs/adr/0001-belljar-product.md); step 4a and its measured gates are in [ADR 0007](docs/adr/0007-step-4a-a-static-program-reads-an-image.md), [ADR 0008](docs/adr/0008-step-4a-measured-gates-and-the-open-gaps.md) and [ADR 0009](docs/adr/0009-step-4a-the-walk-meets-its-gate.md).

## Build and test

Needs Rust with the `aarch64-unknown-none-softfloat` target and `ld.lld` for the sentry, and macOS on Apple silicon for the hypervisor. The rustup toolchain is used by `belljar-hvf`'s build script.

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The hypervisor tests need the `com.apple.security.hypervisor` entitlement. `.cargo/config.toml` signs test and run binaries with `.cargo/sign-and-run.sh`, so `cargo test` signs first. The hypervisor and CLI tests are in the local 5-minute group; the walk measurement is in `measurements/belljar/` of the organisation repository and runs with ledgerbook.
