# belljar spike 1

The program and specs of [belljar ADR x397](../../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md); the result is [ADR x397](../../../docs/adr/2026-12-09-135446-x397-sentry-machine-and-image-file-calls.md). It is thrown away when belljar's step 4 starts the real crates. It is not a crate of belljar.

## The program

| Part | Is |
|---|---|
| `guest/program.c` | The guest: a static aarch64 Linux ELF with no libc, linked at `0x40200000` by `guest/program.ld`. It times 1,000,000 `getpid` and 100,000 `getppid` calls with `CNTVCT_EL0`, writes its results as JSON, and calls `exit_group` |
| `guest/sentry.S` | The sentry at EL1: a vector table that answers `getpid` from memory and sends every other call to the host with `hvc #0`; any other exception with `hvc #1` or `hvc #2` |
| `src/lib.rs` | What needs no hypervisor: the layout of guest memory, the ELF loader, the page tables (4 KiB granule, identity, sentry block EL1 only, program block EL0) and the host's answers |
| `src/vm.rs` | The run on Hypervisor.framework, through its own `extern "C"` declarations: one VM, one vCPU, 4 MiB of guest memory |
| `build.rs` | Builds the guest and the sentry with `clang` and `ld.lld` (`BELLJAR_SPIKE_CLANG`, `BELLJAR_SPIKE_LLD` name others) |

`spike-1 --help` prints its usage: `run [--quiet]` runs the guest; `host` times `getpid` and `getppid` on macOS. The binary must be signed with `entitlements.plist`:

```sh
cargo build --release && codesign -s - -f --entitlements entitlements.plist target/release/spike-1
```

The specs' setup does this.

## The specs

| Spec | Cells | Runs |
|---|---|---|
| `start-spec.toml` | `process-vm` (`spike-1 run --quiet`) and `microvm` (a sandbox's `vm run -- true`, its default policy), `output = "none"` | 10 each, one warm-up, interleaved |
| `call-guest-spec.toml` | `guest`: the calls' cost in the guest, the setup and run times, the exits | 10, one warm-up |
| `call-host-spec.toml` | `host`: the same calls on macOS | 10, one warm-up |

The microVM needs its release build, with its runner signed with its own hypervisor entitlement. How to run a spec is in [the folder's README](../README.md).

## Test

`cargo test`, in about a second, on the developer's Mac (the local 5-minute group):
- the loader refuses what is not a static aarch64 executable, and a segment outside the program's block;
- the tables map the region and nothing else, and the program cannot reach the sentry's block;
- the host refuses a call it does not know, and a write outside the program's memory;
- the guest runs to `exit_group` under the sentry, with 100,002 exits and a `getpid` under 6.4 µs.

The last test copies the binary and signs it, so it runs only on macOS on Apple silicon.
