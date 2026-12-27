# belljar

belljar runs an untrusted Linux program in a hardware-isolated process with no guest kernel. The program's files are a read-only image of a folder, its writes are kept in a layer file beside it, and it reaches nothing else.

Part of the [chrysopoet](https://github.com/chrysopoet) family.

Stage: incubating.

It is verified in behaviour on macOS on Apple silicon only; Linux and Windows are not verified.

## Why belljar

- **Reads every file of a 100,000-file tree in about 15 ms** on an Apple M5 Pro, with its file calls answered inside the machine.
- **Maps a sealed image read-only from its file,** so reading the whole of a 64 MiB image adds no memory to the host process.
- **Keeps a program's writes in a layer file,** written inside the machine and spilled to the file past 64 MiB, so written data stops costing the host memory.
- **Gives back the memory a program frees,** in whole 2 MiB blocks, so the host's memory falls again after the program lets go of it.
- **Checks an image once and refuses a damaged one** before a program runs, and does not check an unchanged image again on later runs.

### How it works

Each program runs in its own machine: the host gives it memory and a processor, and no kernel runs in between. A small sentry runs in that machine at kernel privilege and answers the program's system calls. File calls are answered inside the machine, from the image's index. The program's output and its exit reach the host; a call the sentry cannot answer ends the run with an error, and is never guessed. The [macOS platform](crates/belljar-hvf/README.md) runs the machine, and the [sentry's answers](crates/belljar-linux/README.md) cover the file calls.

Before a run, the host checks the image's structure and maps it read-only from its file, so its pages are the host's page cache and not a copy. The [core](crates/belljar/README.md) defines a run and the platform port that runs it. The command is one adapter over it, and other programs can use the same libraries ([consumer tests](crates/belljar-consumer/README.md)).

Processes in the same writable world can exchange bytes through a Unix
stream socket bound to a path. A listener creates a socket file in the
world's layer. It opens no listener on the host. See the [Go example and
limits](docs/adr/2026-12-27-143739-em46-pathname-unix-streams-within-a-world.md).

## Quick start

### Install

You need:

- A Mac with Apple silicon, running macOS. It is the one system verified in behaviour.
- Rust with the `aarch64-unknown-none-softfloat` target, which builds the sentry.
- The LLVM linker `ld.lld`, which links the sentry.
- clang, from the Xcode command line tools, which builds the test programs used in the example below.
- [carboy](https://github.com/chrysopoet/carboy), cloned beside belljar. belljar uses it as a path dependency.

```sh
rustup target add aarch64-unknown-none-softfloat
brew install lld
mkdir -p repos/belljar repos/carboy
git clone https://github.com/chrysopoet/belljar repos/belljar/src
git clone https://github.com/chrysopoet/carboy repos/carboy/src
cd repos/belljar/src
cargo build -p belljar-cli
cargo run -q -p belljar-cli -- preflight
```

Run the command with `cargo run -p belljar-cli -- ...`. It signs the binary with the hypervisor entitlement before it runs.

### Use

Pack a folder into an image, then run a program on it:

```sh
demo=$(mktemp -d)
mkdir "$demo/tree" && printf 'hello from the image\n' > "$demo/tree/hello.txt"
# carboy packs the folder into an image; its measure example does it, as carboy has no command yet
cargo run -q --manifest-path ../../carboy/src/Cargo.toml --example measure -- pack "$demo/tree" "$demo/project.img" > /dev/null
# the test programs, as aarch64 Linux files; any such program works, static or dynamically linked
cargo run -q -p belljar-testkit --example programs -- "$demo/programs"
cargo run -q -p belljar-cli -- run --image "$demo/project.img" -- "$demo/programs/cat.elf" hello.txt
```

```text
hello from the image
belljar: the program exited with status 0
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
- **Decisions:** the design is in [`docs/adr/`](docs/adr), starting with [ADR 4bc4](docs/adr/2026-12-09-124338-4bc4-belljar-product.md).
- **Parts:** each crate in [`crates/`](crates) has its own README.

## License
