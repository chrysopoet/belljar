# belljar

Process VM. Runs an untrusted Linux program in a hardware-isolated process with no guest kernel, on macOS, Linux and Windows: a small sentry of its own answers the program's system calls, and a running world can be cloned.

Part of the [chrysopoet](https://github.com/chrysopoet) family. Stage: not started.

## Decisions

The design is recorded in [`docs/adr/`](docs/adr/). Start with [ADR 0001](docs/adr/0001-belljar-product.md).
