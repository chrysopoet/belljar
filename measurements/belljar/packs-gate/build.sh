#!/bin/sh
# belljar ADR zyq4, the build gate from packs: one cold `cargo build --release --offline` of a
# project, on the host (Homebrew's cargo, macOS) or in a world whose root is potion's userland and
# Rust packs (make-root.sh), with a layer. Prints the machine's 1-minute load average when the
# build started, as {"load_1m": N}; exits 1 when the build does not end 0.
#   build.sh host|world PROJECT
set -eu
where=$1
project=$2
load=$(sysctl -n vm.loadavg | awk '{print $2}')
case $where in
host)
  # From the project's folder, so cargo finds its .cargo/config.toml (the vendored crates).
  cd "/tmp/belljar-packs/host/$project"
  CARGO_TARGET_DIR="/tmp/belljar-packs/host-target-$project" cargo build --release --offline --quiet >&2
  ;;
world)
  # belljar exits 0 when the run completed, whatever the program's status: the build must end 0.
  out=$(target/release/belljar run --json \
    --image /tmp/belljar-packs/root.img --layer /tmp/belljar-packs/world.layer -- \
    /tmp/potion-cs-mnt/root-packs-gate/usr/bin/dash -c "export HOME=/root PATH=/usr/local/rustup/toolchains/1.100.1-aarch64-unknown-linux-gnu/bin:/usr/local/cargo/bin:/usr/bin:/bin CARGO_HOME=/usr/local/cargo CARGO_TARGET_DIR=/tmp/target; cd /work/$project; exec cargo build --release --offline --quiet")
  case $out in
  *'"status":0'*) ;;
  *) echo "$out" >&2; exit 1 ;;
  esac
  ;;
*) echo "build.sh: host or world, not $where" >&2; exit 2 ;;
esac
printf '{"load_1m": %s}\n' "$load"
