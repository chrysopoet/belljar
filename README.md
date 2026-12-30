# belljar

No-guest-kernel Linux process VM and snapshot-image toolkit in Rust. Runs an untrusted aarch64 Linux program in a hardware-isolated VM on Apple silicon without booting a guest kernel: the program reads a sealed read-only image of a folder, keeps its writes in a copy-on-write layer file beside it, and reaches nothing else.

Part of the [chrysopoet](https://github.com/chrysopoet) family. The interface may still change.

Stage: incubating.

It is verified in behaviour on macOS on Apple silicon only; Linux and Windows are not verified.

## Why belljar

- **Reads every file of a 100,000-file tree in about 15 ms** on an Apple M5 Pro, with its file calls answered inside the machine.
- **Maps a sealed image read-only from its file,** so reading the whole of a 64 MiB image adds no memory to the host process.
- **Keeps a program's writes in a layer file,** written inside the machine and spilled to the file past 64 MiB, so written data stops costing the host memory.
- **Gives back the memory a program frees,** in whole 2 MiB blocks, so the host's memory falls again after the program lets go of it.
- **Checks an image once and refuses a damaged one** before a program runs, and does not check an unchanged image again on later runs.
- **Confines macOS hypervisor access under App Sandbox by default,** so downstream applications can embed `belljar` through [`belljar-runner`](crates/belljar-runner/README.md) with `com.apple.security.app-sandbox` and caller-scoped path grants without signing their main executable.
- **Enforces hardware guest memory protections and guard pages,** including `PROT_READ`/`PROT_WRITE`/`PROT_EXEC`/`PROT_NONE`, ELF segment permissions, W^X transitions, non-executable stacks, and continuous fuzz targets. See the [Threat Model](docs/threat-model.md).

### How it works

Each program runs in its own machine: the host gives it memory and a processor, and no kernel runs in between. A small sentry runs in that machine at kernel privilege and answers the program's system calls. File calls are answered inside the machine, from the [snapshot image](crates/belljar-image/README.md)'s index. The program's output and its exit reach the host; a call the sentry cannot answer ends the run with an error, and is never guessed. The [macOS platform](crates/belljar-hvf/README.md) runs the machine, and the [sentry's answers](crates/belljar-linux/README.md) cover the file calls.

Before a run, the host packs or checks the image's structure ([`belljar-layer`](crates/belljar-layer/README.md)) and maps it read-only from its file, so its pages are the host's page cache and not a copy. The [core](crates/belljar/README.md) defines a run and the platform port that runs it. Downstream callers can either run in-process via `HvfPlatform` or confine `com.apple.security.hypervisor` to the out-of-process [`belljar-runner`](crates/belljar-runner/README.md) helper via `HelperPlatform`. The command is one adapter over the core, and other programs use the same libraries ([consumer tests](crates/belljar-consumer/README.md)).

Processes in the same writable world can exchange bytes through a Unix
stream socket bound to a path. A listener creates a socket file in the
world's layer. It opens no listener on the host. See the [Go example and
limits](docs/adr/2026-12-27-143739-em46-pathname-unix-streams-within-a-world.md).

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

### Embed from an unsigned host binary on macOS

Use [`belljar-runner`](crates/belljar-runner/README.md) when your main binary should not carry `com.apple.security.hypervisor`:

```rust,no_run
use std::path::Path;
use belljar::{Platform, World};
use belljar_layer::{snapshot, DirSource};
use belljar_runner::{entitlement, HelperPlatform};

# fn run_example(tree: &Path, image: &Path, runner_bin: &Path, signed_runner: &Path, elf: Vec<u8>) -> Result<(), Box<dyn std::error::Error>> {
snapshot(&DirSource::new(tree), image)?;
entitlement::stage_signed_copy(runner_bin, signed_runner)?;
let mut platform = HelperPlatform::new(signed_runner)?;
let outcome = platform.run(&World::new(elf).image(image))?;
assert_eq!(outcome.status, 0);
# Ok(())
# }
```

### Confine the host reader on macOS

For the sealed example above, the [reader packager](crates/belljar-cli/tools/sandbox-reader.zsh)
signs a copy of the release CLI with App Sandbox and Hypervisor.
It adds two [read-only path exceptions](https://developer.apple.com/library/archive/documentation/Miscellaneous/Reference/EntitlementKeyReference/Chapters/AppSandboxTemporaryExceptionEntitlements.html)
for the image and guest program. Run from a trusted checkout on Apple
silicon with `jq` in `/usr/bin`. Use a private directory and stable
input files. The grant follows a path, so replacing its contents changes
what the reader can open. The bundle records both absolute paths.

```sh
cargo build --locked --release -p belljar-cli --bin belljar
reader=$(zsh -f crates/belljar-cli/tools/sandbox-reader.zsh "$demo/project.img" \
    "$demo/programs/cat.elf" "$demo/Reader.app") || exit 1
codesign --verify --strict "$demo/Reader.app" || exit 1
codesign -d --entitlements - "$reader"
"$reader" run --json --image "$demo/project.img" -- "$demo/programs/cat.elf" hello.txt
```

Check for guest status zero and `hello from the image`. After interruption,
discard an incomplete bundle and use a new destination. The packager
refuses an existing destination. No read-write or network exceptions are
added. The standard app container can persist across runs. Keep inherited
file descriptors private. This option covers a standalone image and
program. The normal CLI, library, writable layers and extra images keep
their existing behavior.

Run the [reader check](crates/belljar-cli/tests/sandbox-reader.zsh)
with `zsh -f crates/belljar-cli/tests/sandbox-reader.zsh "$demo"` to
verify the allowed read and three refusals on disposable inputs.

## Explore further

Belljar exits zero when it delivers a completed run, even when the guest exits with an error. On the Mac setup above, run this example with Python 3 to check the guest separately. The test guest exits with status 42.

```sh
"${BELLJAR:-target/debug/belljar}" run --json-details --image "$demo/project.img" -- "$demo/programs/exit_status.elf" > "$demo/result.json" &&
python3 -c 'import json,sys; d=json.load(open(sys.argv[1])); assert d["run"]["status"] == 42 and not d["guest_success"]' "$demo/result.json"
```

`--json-details` wraps the usual `--json` result under `run`. Its `output_lossy` flag identifies invalid UTF-8 replaced for display. `run.output_len` counts original bytes from both guest output descriptors. Omit both JSON switches to capture exact bytes on stdout.

Cancellation exits 130. A platform failure exits 1. A closed output pipe exits 141 and other delivery failures exit 1. If stderr reports completion, inspect any saved layer before deciding to repeat the run.

- [Create and resume a layer](crates/belljar-cli/README.md#layer-lifecycle) and reopen a project with base or shared images.
- **Commands and formats:** `belljar --help` shows usage and exits. `belljar schema` prints the JSON formats and error codes.
- **Security:** [Threat Model](docs/threat-model.md), [ADR trbk](docs/adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md), and libFuzzer harnesses in [`fuzz/`](fuzz).
- **Decisions:** the design is in [`docs/adr/`](docs/adr), starting with [ADR 4bc4](docs/adr/2026-12-09-124338-4bc4-belljar-product.md), [ADR hfk2](docs/adr/2026-12-30-080902-hfk2-consolidate-image-and-layer-crates-into-belljar-and-provide.md), and [ADR trbk](docs/adr/2026-12-30-095301-trbk-harden-belljar-with-fuzz-targets-enforced-page-protections-d.md).
- **Parts:** each crate in [`crates/`](crates) has its own README.

## License

Dual-licensed under MIT or Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
