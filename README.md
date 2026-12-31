# Chrysopoet VM (`poet-vm`)

<p align="center"><img src="docs/emblem.svg" alt="Chrysopoet VM" width="84"></p>

No-guest-kernel Linux process VM and snapshot-image toolkit in Rust. Runs an untrusted aarch64 Linux program in a hardware-isolated VM on Apple silicon without booting a guest kernel: the program reads a sealed read-only image of a folder, keeps its writes in a copy-on-write layer file beside it, and reaches nothing else.

Part of the [chrysopoet](https://github.com/chrysopoet) family. Track: Go deeper (process VM engine & Rust library).

Just want to sandbox an AI coding agent? Start with [chrysopoet/sandbox](https://github.com/chrysopoet/sandbox) (`poet sandbox`) — `poet-vm` is the lower-level VM engine inside it.

Stage: public.

It is verified in behaviour on macOS on Apple silicon only; Linux and Windows are not verified.

## Why poet-vm

- **Reads every file of a 100,000-file tree in about 15 ms** on an Apple M5 Pro, with its file calls answered inside the machine.
- **Maps a sealed image read-only from its file,** so reading the whole of a 64 MiB image adds no memory to the host process, while writes stay in a copy-on-write layer file that spills past 64 MiB.
- **Gives back the memory a program frees,** in whole 2 MiB blocks, so the host's memory falls again after the program lets go of it.
- **Checks an image once and refuses a damaged one** before a program runs, and does not check an unchanged image again on later runs.
- **Confines macOS hypervisor access under App Sandbox by default and enforces hardware page protections,** including W^X transitions, non-executable stacks, guard pages, and continuous fuzz targets.

### How it works

Each program runs in its own machine with no guest kernel: a small sentry runs at kernel privilege and answers system calls directly from the [snapshot image](crates/poet-vm-image/README.md) and copy-on-write [layer](crates/poet-vm-layer/README.md). The [macOS platform](crates/poet-vm-hvf/README.md) runs the machine, the [sentry](crates/poet-vm-linux/README.md) handles file calls and [in-world Unix sockets](docs/adr/linux-runtime-and-boundary.md), and any unsupported call ends the run with an error rather than being guessed.

Before a run, the host verifies the image once and maps it read-only from the host's page cache. The [core](crates/poet-vm/README.md) defines the run and platform port; downstream callers run in-process or confine `com.apple.security.hypervisor` to the out-of-process [`poet-vm-runner`](crates/poet-vm-runner/README.md) helper, while the CLI and [consumer tests](crates/poet-vm-consumer/README.md) use the same libraries.

## Quick start

### Install

You need:

- A Mac with Apple silicon, running macOS. It is the one system verified in behaviour.
- Rust 1.89 or later, with the `aarch64-unknown-none-softfloat` target (builds the guest sentry).
- The LLVM linker `ld.lld` (links the guest sentry; override with `POET_VM_LLD=/path/to/ld.lld` if not on `PATH`).
- `clang`, from the Xcode command line tools (builds the test programs in `poet-vm-testkit`).

Add `poet-vm` to your `Cargo.toml` using a pinned Git tag:

```toml
[dependencies]
poet-vm = { git = "https://github.com/chrysopoet/vm", tag = "v0.2.0" }
poet-vm-layer = { git = "https://github.com/chrysopoet/vm", tag = "v0.2.0" }
poet-vm-runner = { git = "https://github.com/chrysopoet/vm", tag = "v0.2.0" }
```

Or clone and build locally:

```sh
rustup target add aarch64-unknown-none-softfloat
brew install lld
git clone https://github.com/chrysopoet/vm
cd vm
cargo build -p poet-vm-cli
cargo run -q -p poet-vm-cli -- preflight
```

Run the command with `cargo run -p poet-vm-cli -- ...`. It signs the binary with the hypervisor entitlement before it runs.

### Use

Pack a folder into an image, then run a program on it:

```sh
demo=$(mktemp -d)
mkdir "$demo/tree" && printf 'hello from the image\n' > "$demo/tree/hello.txt"
cargo run -q -p poet-vm-layer --example pack -- "$demo/tree" "$demo/project.img"
cargo run -q -p poet-vm-testkit --example programs -- "$demo/programs"
cargo run -q -p poet-vm-cli -- run --image "$demo/project.img" -- "$demo/programs/cat.elf" hello.txt
```

```text
hello from the image
poet-vm: the program exited with status 0
```

`poet-vm` exits 0 when a run completes even if the guest exits non-zero; pass `--json-details` to check `guest_success` separately:

```sh
"${POET_VM:-target/debug/poet-vm}" run --json-details --image "$demo/project.img" -- "$demo/programs/exit_status.elf" > "$demo/result.json" &&
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["run"]["status"] == 42 and not d["guest_success"]' "$demo/result.json"
```

## Explore further

- **Go further:** agent sandboxing in [chrysopoet/sandbox](https://github.com/chrysopoet/sandbox), unified CLI in [chrysopoet/poet](https://github.com/chrysopoet/poet), and runnable workflows in [chrysopoet/examples](https://github.com/chrysopoet/examples).
- **Commands and formats:** `poet-vm --help` and `poet-vm schema` describe usage, `--json`/`--json-details`, exit codes and error codes; see [`poet-vm-cli`](crates/poet-vm-cli/README.md) and [`poet-vm-runner`](crates/poet-vm-runner/README.md#embedding-from-an-unsigned-host-binary-on-macos).
- **Security & compatibility:** [Threat Model](docs/threat-model.md), [Linux Compatibility & Conformance Boundaries](docs/compatibility.md), and libFuzzer harnesses in [`fuzz/`](fuzz).
- **Decisions, measurements & crates:** [`docs/STATE.md`](docs/STATE.md), [`docs/adr/`](docs/adr), historical spikes in [`measurements/`](measurements/belljar/README.md), and per-crate READMEs in [`crates/`](crates).

## License

Dual-licensed under MIT or Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
