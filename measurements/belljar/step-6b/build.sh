#!/bin/sh
# belljar ADR 0046: one cold `cargo build --release --offline` of a project, on the host or in a
# world.  build.sh host|world PROJECT
set -eu
where=$1
project=$2
B=./repos/belljar/src
case $where in
host)
  # From the project's folder, so cargo finds its .cargo/config.toml (the vendored crates).
  cd "/tmp/belljar-0046/$project"
  CARGO_TARGET_DIR="/tmp/belljar-0046/host-target-$project" exec cargo build --release --offline --quiet
  ;;
world)
  # belljar exits 0 when the run completed, whatever the program's status: the build must end 0.
  out=$("$B/.cargo/sign-and-run.sh" "$B/target/release/belljar" run --json \
    --image /tmp/belljar-gate/root.img --layer /tmp/belljar-0046/world.layer -- \
    /tmp/belljar-gate/root/usr/bin/dash -c "export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/bin:/usr/bin:/bin CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target; cd /work/$project; exec cargo build --release --offline --quiet")
  case $out in
  *'"status":0'*) ;;
  *) echo "$out" >&2; exit 1 ;;
  esac
  ;;
esac
