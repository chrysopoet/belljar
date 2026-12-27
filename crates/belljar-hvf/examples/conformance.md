# One Linux reference case

The runner accepts a static AArch64 Linux executable, a SHA-256 from
the reference run, its combined stdout and stderr and the arguments
after argv[0]. A match means exit zero and identical bytes. The runner
trusts the operator to supply the right reference and arguments. It
does not identify skipped tests or authenticate a transcript.

## Offline control on Apple silicon

Use a private empty scratch directory as TMPDIR. From the repository root
run the following commands. Cargo signs the example before execution.

```sh
cargo test --locked --offline -p belljar-hvf --example conformance
cargo run --locked --offline -p belljar-testkit --example programs -- "$TMPDIR/programs"
cargo run --locked --offline -p belljar-hvf --example conformance -- \
    "$TMPDIR/case-7" "$TMPDIR/programs/replay.elf" \
    a766f2134cb6ca96d719331f272c3b7fa5b020621ba523e46ce68fbce7289124 \
    crates/belljar-hvf/examples/replay-7.txt 7
```

The [ARM64 Linux replay](../../belljar-testkit/README.md#linux-replay)
supplies the seed 7 output. The test checks the packed bytes and mode,
a stale case directory, a changed digest, a dynamic loader, an output
prefix, a wrong exit and unsupported syscall 1000. Keep the existing
replay test for layer contents. This control covers neither upstream suite.

## Initial upstream cases

These are build selections for a provisioned cross toolchain. They still
need builds and Linux reference runs. Record the compiler, linker,
sysroot and build tool versions with each result. Keep the built files
and reference inputs together outside the source tree.

* At [gVisor 75fbf8e](https://github.com/google/gvisor/blob/75fbf8ead96c69c70d3c960fff48158868ee977f/test/syscalls/linux/BUILD)
  use the project's Bazel with `build --config=aarch64 --linkopt=-static //test/syscalls/linux:dup_test`.
  Take `bazel-bin/test/syscalls/linux/dup_test`. Start with
  `--gtest_filter=DupTest.Dup --gtest_print_time=0 --gtest_color=no`.
  Require exactly that test to run and pass. It creates a temporary file.
* At [LTP d65d0c1](https://github.com/linux-test-project/ltp/blob/d65d0c1f5ba816632b85098d7b385cd64b0d8503/testcases/kernel/syscalls/dup/dup02.c)
  run `make autotools`, configure with `--host=aarch64-linux-gnu`
  and the matching CC, AR and RANLIB, then build with `make all LDFLAGS=-static`.
  Select `testcases/kernel/syscalls/dup/dup02` with no arguments.
  Require both invalid descriptor checks to pass. Retain the LTP harness
  and reject configuration skips and broken runs.

For each case verify the ELF machine, absence of an interpreter and
absence of needed shared libraries. Reject unavailable static dependencies.
On an authorized ARM64 Linux reference run as an unprivileged user in a
fresh writable directory, with argv[0] set to `probe`, empty stdin,
an empty environment and a writable /tmp. Save merged output in write
order. Repeat with a fresh directory. Only accept two identical successful
transcripts with the expected test count. Keep the kernel version, exact
argv, executable digest and raw outputs. A changing banner or timing
field leaves the case unresolved. Never substitute Belljar output.

Use the command above with a new directory, the verified binary, its
reference digest, output and arguments. The runner packages the same
bytes as /probe in a Carboy image with /tmp and an empty /protected.
It starts those bytes directly with /probe and /protected read-only
and gives the case a fresh writable layer. It requests cancellation
after 30 seconds. Inspect `output` for the actual bytes after a normal
exit. Record unsupported calls, execution errors and output differences
separately. Review harness output before counting a match.
