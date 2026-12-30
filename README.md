# belljar

No-guest-kernel Linux process VM and snapshot-image toolkit in Rust. Runs an untrusted aarch64 Linux program in a hardware-isolated VM on Apple silicon without booting a guest kernel: the program reads a sealed read-only image of a folder, keeps its writes in a copy-on-write layer file beside it, and reaches nothing else.

Part of the [chrysopoet](https://github.com/chrysopoet) family.

Stage: public.

It is verified in behaviour on macOS on Apple silicon only; Linux and Windows are not verified.

## Why belljar

- **Reads every file of a 100,000-file tree in about 15 ms** on an Apple M5 Pro, with its file calls answered inside the machine.
- **Maps a sealed image read-only from its file,** so reading the whole of a 64 MiB image adds no memory to the host process, while writes stay in a copy-on-write layer file that spills past 64 MiB.
- **Gives back the memory a program frees,** in whole 2 MiB blocks, so the host's memory falls again after the program lets go of it.
- **Checks an image once and refuses a damaged one** before a program runs, and does not check an unchanged image again on later runs.
- **Confines macOS hypervisor access under App Sandbox by default and enforces hardware page protections,** including W^X transitions, non-executable stacks, guard pages, and continuous fuzz targets.

### How it works

Each program runs in its own machine with no guest kernel: a small sentry runs at kernel privilege and answers system calls directly from the [snapshot image](crates/belljar-image/README.md) and copy-on-write [layer](crates/belljar-layer/README.md). The [macOS platform](crates/belljar-hvf/README.md) runs the machine, the [sentry](crates/belljar-linux/README.md) handles file calls and [in-world Unix sockets](docs/adr/2026-12-27-143739-em46-pathname-unix-streams-within-a-world.md), and any unsupported call ends the run with an error rather than being guessed.

Before a run, the host verifies the image once and maps it read-only from the host's page cache. The [core](crates/belljar/README.md) defines the run and platform port; downstream callers run in-process or confine `com.apple.security.hypervisor` to the out-of-process [`belljar-runner`](crates/belljar-runner/README.md) helper, while the CLI and [consumer tests](crates/belljar-consumer/README.md) use the same libraries.

## Quick start

### Install

You need:

- A Mac with Apple silicon, running macOS. It is the one system verified in behaviour.
- Rust 1.89 or later, with the `aarch64-unknown-none-softfloat` target (builds the guest sentry).
- The LLVM linker `ld.lld` (links the guest sentry; override with `BELLJAR_LLD=/path/to/ld.lld` if not on `PATH`).
- `clang`, from the Xcode command line tools (builds the test programs in `belljar-testkit`).

Add `belljar` to your `Cargo.toml` using a pinned Git tag:

```toml
[dependencies]
belljar = { git = "https://github.com/chrysopoet/belljar", tag = "v0.1.0" }
belljar-layer = { git = "https://github.com/chrysopoet/belljar", tag = "v0.1.0" }
belljar-runner = { git = "https://github.com/chrysopoet/belljar", tag = "v0.1.0" }
```

Or clone and build locally:

```sh
rustup target add aarch64-unknown-none-softfloat
brew install lld
git clone https://github.com/chrysopoet/belljar
cd belljar
cargo build -p belljar-cli
cargo run -q -p belljar-cli -- preflight
```

Run the command with `cargo run -p belljar-cli -- ...`. It signs the binary with the hypervisor entitlement before it runs.

### Use

Pack a folder into an image, then run a program on it:

```sh
demo=$(mktemp -d)
mkdir "$demo/tree" && printf 'hello from the image\n' > "$demo/tree/hello.txt"
cargo run -q -p belljar-layer --example pack -- "$demo/tree" "$demo/project.img"
# the test programs, as aarch64 Linux files; any such program works, static or dynamically linked
cargo run -q -p belljar-testkit --example programs -- "$demo/programs"
cargo run -q -p belljar-cli -- run --image "$demo/project.img" -- "$demo/programs/cat.elf" hello.txt
```

```text
hello from the image
belljar: the program exited with status 0
```

Belljar exits 0 when a run completes even if the guest exits non-zero; pass `--json-details` to check `guest_success` separately:

```sh
"${BELLJAR:-target/debug/belljar}" run --json-details --image "$demo/project.img" -- "$demo/programs/exit_status.elf" > "$demo/result.json" &&
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["run"]["status"] == 42 and not d["guest_success"]' "$demo/result.json"
```

## Explore further

- **Commands and formats:** `belljar --help` and `belljar schema` describe usage, `--json`/`--json-details`, exit codes (0 completed, 1 platform failure, 2 invalid request, 130 cancelled, 141 closed pipe) and error codes; see [`belljar-cli`](crates/belljar-cli/README.md) for [layer lifecycle](crates/belljar-cli/README.md#layer-lifecycle) and [App Sandbox host-reader confinement](crates/belljar-cli/README.md#confine-the-host-reader-on-macos).
- **Embedding without signing your host binary:** [`belljar-runner`](crates/belljar-runner/README.md#embedding-from-an-unsigned-host-binary-on-macos) runs VMs in an out-of-process App-Sandboxed helper.
- **Security:** [Threat Model](docs/threat-model.md), [ADR trbk](docs/adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md), and libFuzzer harnesses in [`fuzz/`](fuzz).
- **Compatibility:** [Linux Compatibility & Conformance Boundaries](docs/compatibility.md) (pinned LTP/gVisor baselines, 20-repo OSS gauntlet results, and explicit unsupported kernel features).
- **Measurements:** product benchmarks and historical spikes live in [`measurements/belljar/`](measurements/belljar/README.md) and [`measurements/carboy/`](measurements/carboy/README.md).
- **Decisions:** the design is in [`docs/adr/`](docs/adr), starting with [ADR 4bc4](docs/adr/2026-12-09-124338-4bc4-belljar-product.md), [ADR hfk2](docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md), and [ADR trbk](docs/adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md).
- **Parts:** each crate in [`crates/`](crates) has its own README.

## License

Dual-licensed under MIT or Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
